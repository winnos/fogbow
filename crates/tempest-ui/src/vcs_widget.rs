//! Toolbar control, branch picker actions and the worktree save boundary.

use std::{
    cell::{Cell, RefCell},
    io::ErrorKind,
    path::PathBuf,
    rc::Rc,
};

use gpui::{prelude::*, *};
use tempest_git::{Branch, DeleteOutcome, GitError};
use tempest_project::{OpenError, open_file_with_limit};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::{Button, Choice, Dialog},
        documents::{Document, SaveBatch, SavePurpose},
        file_policy::FILE_THRESHOLDS,
        git::{Off, Repo},
        input::InputIdentity,
        theme::Scales,
        tooltip::Rect,
        vcs::{self, BranchSession, Catalog, Page, Row, Target},
    },
    theme_adapter::{ThemeAdapter, color, length},
};

#[derive(Clone, PartialEq, Action)]
#[action(namespace = tempest, no_json)]
struct OpenBranchWidget;

type AfterSave = Box<dyn FnOnce(&mut Foundation, &mut Context<Foundation>)>;

#[derive(Default)]
pub(crate) struct Widget {
    pub(crate) bounds: Rc<Cell<Rect>>,
    untrusted_folder: RefCell<Option<(PathBuf, bool)>>,
    deleting: Option<Branch>,
    after_save: Option<AfterSave>,
    reload: Option<Task<()>>,
    pub(crate) sync: Option<crate::vcs_sync::Pending>,
}

pub(crate) fn register(
    element: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    element
        .on_action(cx.listener(|this, _: &OpenBranchWidget, window, cx| {
            this.open_branches_popup(window, cx);
        }))
        .when(ActionId::Branches.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::Branches, window, cx| {
                this.open_branches_popup(window, cx);
            }))
        })
        .when(ActionId::NewBranch.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::NewBranch, window, cx| {
                this.show_branch_popup(BranchSession::new(Page::Name(None), None), window, cx);
            }))
        })
}

impl Foundation {
    pub(crate) fn vcs_label(&self) -> Option<String> {
        let project = self.project_root.as_ref()?;
        if matches!(self.git.state.repo, Repo::Off(Off::Untrusted)) {
            // This probe only inspects the filesystem. A declined folder never starts Git.
            self.server_trust()?;
            let mut cached = self.vcs.untrusted_folder.borrow_mut();
            if cached.as_ref().is_none_or(|(root, _)| root != project) {
                *cached = Some((project.clone(), tempest_git::discover(project).is_some()));
            }
            if !cached.as_ref().is_some_and(|(_, found)| *found) {
                return None;
            }
        }
        vcs::widget_label(&self.git.state.repo)
    }

    pub(crate) fn vcs_widget_width(
        &self,
        label: &str,
        measure: &impl Fn(&str, bool) -> f32,
        s: &Scales,
    ) -> f32 {
        (measure(label, false).ceil()
            + s.metric.icon_sm
            + s.metric.menu_chevron_size
            + s.space.step_1_5 * 2.
            + s.space.step_2 * 2.)
            .min(s.metric.toolbar_widget_max_width)
    }

    pub(crate) fn vcs_widget_clickable(&self) -> bool {
        matches!(
            self.git.state.repo,
            Repo::Ready(_) | Repo::Off(Off::Untrusted | Off::UntrustedWorktree(_))
        )
    }

    pub(crate) fn vcs_widget(&self, a: &ThemeAdapter, _: &Window) -> impl IntoElement {
        let s = &a.scales;
        let c = &a.theme.color;
        let bounds = self.vcs.bounds.clone();
        let clickable = self.vcs_widget_clickable();
        let busy = self.vcs_sync_operation().is_some();
        let icon = svg()
            .path(if busy {
                "icons/loader-circle.svg"
            } else {
                "icons/git-branch.svg"
            })
            .size(length(s.metric.icon_sm))
            .flex_shrink_0()
            .text_color(color(if busy { c.status_busy } else { c.text_muted }));
        let icon = if busy {
            icon.with_animation(
                "vcs-sync-spinner",
                Animation::new(std::time::Duration::from_secs_f32(
                    s.motion.spinner_period_ms / 1000.,
                ))
                .repeat(),
                |icon, delta| icon.with_transformation(crate::theme_adapter::rotation(delta)),
            )
            .into_any_element()
        } else {
            icon.into_any_element()
        };
        div()
            .id("toolbar-vcs")
            .debug_selector(|| "toolbar-vcs".into())
            .relative()
            .w_full()
            .h(length(s.metric.toolbar_widget_height))
            .px(length(s.space.step_2))
            .rounded(length(s.radius.sm))
            .flex()
            .items_center()
            .gap(length(s.space.step_1_5))
            .text_color(color(c.text_secondary))
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                if clickable || event.click_count >= 2 {
                    cx.stop_propagation();
                }
            })
            .when(clickable, |el| {
                el.hover(|style| style.bg(color(c.fill_hover)))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(OpenBranchWidget), cx)
                    })
            })
            .child(icon)
            .child(
                div()
                    .min_w(length(s.space.step_0))
                    .truncate()
                    .child(self.vcs_label().unwrap_or_default()),
            )
            .when(clickable, |el| {
                el.child(
                    svg()
                        .path("icons/chevron-down.svg")
                        .size(length(s.metric.menu_chevron_size))
                        .flex_shrink_0()
                        .text_color(color(c.text_muted)),
                )
            })
            .child(
                canvas(
                    move |b, _, _| {
                        bounds.set(Rect {
                            x: b.origin.x.into(),
                            y: b.origin.y.into(),
                            width: b.size.width.into(),
                            height: b.size.height.into(),
                        });
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top(length(s.space.step_0))
                .left(length(s.space.step_0))
                .size_full(),
            )
    }

    pub(crate) fn open_branches_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.action_context().dialog_open {
            return;
        }
        let dialog = match &self.git.state.repo {
            Repo::Ready(_) => {
                self.show_branch_popup(BranchSession::new(Page::Branches, None), window, cx);
                return;
            }
            Repo::Off(Off::Untrusted) => {
                let Some(root) = &self.project_root else {
                    return;
                };
                Dialog::trust(root.display().to_string())
            }
            Repo::Off(Off::UntrustedWorktree(root)) => {
                Dialog::trust_repository(root.display().to_string())
            }
            _ => return,
        };
        self.clear_menu(cx);
        self.tooltips.hide_on_input();
        self.replace_dialog(Some(dialog));
        cx.notify();
    }

    pub(crate) fn request_branch_catalog(&mut self, cx: &mut Context<Self>) {
        let token = self.git.state.begin_read();
        let Some(branches) = self
            .popup
            .as_mut()
            .and_then(|popup| popup.branches.as_mut())
        else {
            return;
        };
        if matches!(branches.page, Page::Actions(_)) || branches.requested == Some(token) {
            return;
        }
        branches.requested = Some(token);
        let generation = self.popup_generation;
        self.git_read(
            |repo| {
                Ok::<_, GitError>(Catalog {
                    local: repo.branches()?,
                    remote: repo.remote_branches()?,
                })
            },
            move |this, result, cx| {
                if this.popup_generation != generation {
                    return;
                }
                let Some(popup) = &mut this.popup else {
                    return;
                };
                let Some(branches) = &mut popup.branches else {
                    return;
                };
                match result {
                    Ok(catalog) => branches.set_catalog(&mut popup.state, catalog),
                    Err(error) => this.show_branch_error("Could not list branches", error),
                }
                cx.notify();
            },
            cx,
        );
    }

    pub(crate) fn accept_branch_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(branches) = self
            .popup
            .as_ref()
            .and_then(|popup| popup.branches.as_ref())
        else {
            return;
        };
        let Some(row) = branches.rows.get(index).cloned() else {
            return;
        };
        match row {
            Row::Branch(target) => {
                self.show_branch_popup(
                    BranchSession::new(Page::Actions(target), branches.catalog.clone()),
                    window,
                    cx,
                );
            }
            Row::NewBranch(target) => {
                self.show_branch_popup(
                    BranchSession::new(Page::Name(target), branches.catalog.clone()),
                    window,
                    cx,
                );
            }
            Row::Checkout(target) => {
                self.close_popup(window, cx);
                self.save_vcs_worktree(
                    Box::new(move |this, cx| {
                        this.run_branch_change(
                            "Checkout",
                            move |repo| match target {
                                Target::Local(branch) => repo.switch(&branch.name),
                                Target::Remote(branch) => {
                                    repo.checkout_remote(&branch.remote, &branch.name)
                                }
                            },
                            cx,
                        );
                    }),
                    cx,
                );
            }
            Row::Delete(branch) => {
                self.close_popup(window, cx);
                self.confirm_branch_delete(branch, false, cx);
            }
            Row::Heading(_) => {}
            Row::Sync(operation, true) => {
                self.close_popup(window, cx);
                self.start_vcs_sync(operation, cx);
            }
            Row::Cancel(_) => {
                self.close_popup(window, cx);
                self.request_cancel_vcs_sync(cx);
            }
            Row::Sync(_, false) => {}
        }
    }

    pub(crate) fn accept_branch_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(branches) = self
            .popup
            .as_ref()
            .and_then(|popup| popup.branches.as_ref())
        else {
            return;
        };
        let Page::Name(target) = &branches.page else {
            return;
        };
        let Some(name) = self.line_input.as_ref().map(|input| input.text()) else {
            return;
        };
        if branches.name_message(&name).is_some() {
            return;
        }
        let start = target.as_ref().map(Target::reference);
        self.close_popup(window, cx);
        self.save_vcs_worktree(
            Box::new(move |this, cx| {
                this.run_branch_change(
                    "New Branch",
                    move |repo| repo.create_branch(&name, start.as_deref()),
                    cx,
                );
            }),
            cx,
        );
    }

    fn run_branch_change(
        &mut self,
        operation: &'static str,
        job: impl FnOnce(&tempest_git::Repository) -> Result<(), GitError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.git_mutation(
            operation,
            false,
            move |repo, _, _| job(repo),
            move |this, result, cx| {
                this.refresh_vcs_documents(cx);
                if let Err(error) = result {
                    this.show_branch_error(&format!("{operation} failed"), error);
                }
            },
        );
        cx.notify();
    }

    fn confirm_branch_delete(&mut self, branch: Branch, force: bool, cx: &mut Context<Self>) {
        let mut dialog = if force {
            Dialog::notice(
                format!("Force delete \"{}\"?", branch.name),
                format!(
                    "Git reports that this branch has unmerged commits. Its tip is {}.",
                    vcs::short_oid(&branch.oid)
                ),
            )
        } else {
            Dialog::notice(
                format!("Delete \"{}\"?", branch.name),
                "This removes the local branch reference.".into(),
            )
        };
        dialog.buttons = vec![
            Button {
                choice: Choice::Cancel,
                title: "Cancel",
                primary: false,
            },
            Button {
                choice: if force {
                    Choice::ForceDeleteBranch
                } else {
                    Choice::DeleteBranch
                },
                title: if force { "Force Delete" } else { "Delete" },
                primary: true,
            },
        ];
        self.vcs.deleting = Some(branch);
        self.replace_dialog(Some(dialog));
        cx.notify();
    }

    pub(crate) fn respond_branch_delete(&mut self, choice: Choice, cx: &mut Context<Self>) -> bool {
        if !self.dialog.as_ref().is_some_and(Dialog::is_branch_delete) {
            return false;
        }
        let accepted = self.dialog.as_ref().is_some_and(|dialog| {
            matches!(choice, Choice::DeleteBranch | Choice::ForceDeleteBranch)
                && dialog.buttons.iter().any(|button| button.choice == choice)
        });
        let branch = self.vcs.deleting.take();
        self.replace_dialog(None);
        if let Some(branch) = branch.filter(|_| accepted) {
            let force = choice == Choice::ForceDeleteBranch;
            let expected = branch.clone();
            self.git_write(
                "Delete Branch",
                false,
                move |repo, _, _| {
                    if !repo.branches()?.iter().any(|local| local == &expected) {
                        return Err(GitError::Failed {
                            code: None,
                            stderr: "The branch changed. Select it again before deleting.".into(),
                        });
                    }
                    repo.delete_branch(&expected.name, force)
                },
                move |this, result, cx| match result {
                    Ok(DeleteOutcome::Deleted) => (),
                    Ok(DeleteOutcome::NotMerged) => this.confirm_branch_delete(branch, true, cx),
                    Err(error) => this.show_branch_error("Could not delete branch", error),
                },
            );
        }
        cx.notify();
        true
    }

    fn show_branch_error(&mut self, title: &str, error: GitError) {
        let message = match error {
            GitError::Failed { stderr, .. } if !stderr.trim().is_empty() => {
                stderr.trim().to_owned()
            }
            error => error.to_string(),
        };
        self.replace_dialog(Some(Dialog::notice(title.into(), message)));
    }

    pub(crate) fn save_vcs_worktree(&mut self, action: AfterSave, cx: &mut Context<Self>) {
        if self.action_context().dialog_open {
            return;
        }
        self.flush_pending_command(cx);
        self.break_edit_run();
        let Repo::Ready(ready) = &self.git.state.repo else {
            return;
        };
        let pending = self
            .documents
            .tabs
            .iter()
            .filter(|doc| {
                doc.dirty
                    && doc
                        .file
                        .as_ref()
                        .map_or(doc.path.as_path(), |file| file.key().path())
                        .starts_with(&ready.worktree)
            })
            .map(|doc| doc.id)
            .collect();
        self.vcs.after_save = Some(action);
        self.save_batch = Some(SaveBatch {
            pending,
            purpose: SavePurpose::KeepOpen,
        });
        self.advance_save_batch(cx);
        self.finish_vcs_save(cx);
    }

    pub(crate) fn finish_vcs_save(&mut self, cx: &mut Context<Self>) {
        if self.save_batch.is_none()
            && let Some(action) = self.vcs.after_save.take()
            && self.dialog.is_none()
        {
            action(self, cx);
        }
    }

    pub(crate) fn cancel_vcs_save(&mut self) {
        self.vcs.after_save = None;
    }

    fn vcs_document_has_composition(&self, doc: &Document) -> bool {
        self.input.composition.as_ref().is_some_and(|composition| {
            composition.matches(
                InputIdentity::Document(doc.id),
                doc.version,
                &doc.selections,
            )
        })
    }

    pub(crate) fn refresh_vcs_documents(&mut self, cx: &mut Context<Self>) {
        self.vcs.reload = None;
        let Repo::Ready(ready) = &self.git.state.repo else {
            return;
        };
        let targets: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter_map(|doc| {
                let file = doc.file.as_ref()?;
                (!doc.dirty
                    && !self.vcs_document_has_composition(doc)
                    && doc.read_only_reason.is_none()
                    && doc.merge().is_none()
                    && !doc.is_diff()
                    && file.key().path().starts_with(&ready.worktree))
                .then(|| {
                    (
                        doc.id,
                        doc.version,
                        doc.path.clone(),
                        file.key().path().to_owned(),
                        file.known_mtime(),
                    )
                })
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            targets
                .into_iter()
                .filter_map(|(id, version, path, disk, mtime)| {
                    if disk
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .is_ok_and(|actual| actual == mtime)
                    {
                        return None;
                    }
                    Some((
                        id,
                        version,
                        path,
                        open_file_with_limit(&disk, FILE_THRESHOLDS.max_file_bytes),
                    ))
                })
                .collect::<Vec<_>>()
        });
        self.vcs.reload = Some(cx.spawn(async move |this, cx| {
            let changes = task.await;
            let _ = this.update(cx, |this, cx| {
                for (id, version, path, opened) in changes {
                    if this.refactor_document_busy(id) {
                        continue;
                    }
                    this.flush_document_syntax(id, cx);
                    if !this.documents.get(id).is_some_and(|doc| {
                        doc.version == version
                            && doc.path == path
                            && doc.merge().is_none()
                            && !doc.dirty
                            && !this.vcs_document_has_composition(doc)
                            && doc.file.is_some()
                    }) {
                        continue;
                    }
                    match opened {
                        Ok(opened) => {
                            if this.documents.complete_reload(id, version, opened).is_ok() {
                                this.reconcile_document_bookmarks(id);
                                this.request_syntax(id, Vec::new(), cx);
                            }
                        }
                        Err(OpenError::Io(error)) if error.kind() == ErrorKind::NotFound => {
                            this.documents.close(id);
                        }
                        Err(_) => {}
                    }
                }
                this.ensure_active_tab_visible();
                this.sync_language_server(cx);
                this.reset_caret(cx);
                cx.notify();
            });
        }));
    }
}
