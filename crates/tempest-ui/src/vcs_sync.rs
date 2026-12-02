//! Dispatch and display cancellable Git sync jobs on the existing repository session.

use std::sync::{Arc, Weak};

use gpui::{prelude::*, *};
use tempest_git::{Cancel, Integrate, Progress, PushOptions, Repository, SyncError, UpdateOutcome};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::{Button, Choice, Dialog},
        git::Repo,
        vcs::{Feedback, NextStep, SyncOperation},
    },
    theme_adapter::{ThemeAdapter, length, tabular_figures},
};

pub(crate) struct Pending {
    repository: Weak<Repository>,
    operation: SyncOperation,
    cancel: bool,
}

impl Pending {
    pub(crate) fn new(repository: &Arc<Repository>, operation: SyncOperation) -> Self {
        Self {
            repository: Arc::downgrade(repository),
            operation,
            cancel: false,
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
            ActionId::UpdateProject.spec().enabled(context, true),
            |el| {
                el.on_action(cx.listener(|this, _: &actions::UpdateProject, _, cx| {
                    this.start_vcs_sync(SyncOperation::Update, cx);
                }))
            },
        )
        .when(ActionId::Push.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::Push, _, cx| {
                this.start_vcs_sync(SyncOperation::Push, cx);
            }))
        })
        .when(ActionId::Fetch.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::Fetch, _, cx| {
                this.start_vcs_sync(SyncOperation::Fetch, cx);
            }))
        })
        .when(
            ActionId::CancelGitOperation.spec().enabled(context, true),
            |el| {
                el.on_action(cx.listener(|this, _: &actions::CancelGitOperation, _, cx| {
                    this.request_cancel_vcs_sync(cx);
                }))
            },
        )
        .when(ActionId::Pull.spec().enabled(context, true), |el| {
            el.on_action(cx.listener(|this, _: &actions::Pull, _, cx| {
                this.start_vcs_sync(SyncOperation::Pull, cx);
            }))
        })
}

impl Foundation {
    pub(crate) fn vcs_sync_operation(&self) -> Option<SyncOperation> {
        let pending = self.vcs.sync.as_ref()?;
        let session = self.git.session.as_ref()?;
        std::ptr::eq(pending.repository.as_ptr(), Arc::as_ptr(&session.repo))
            .then_some(pending.operation)
    }

    pub(crate) fn start_vcs_sync(&mut self, operation: SyncOperation, cx: &mut Context<Self>) {
        if self.action_context().dialog_open
            || !matches!(self.git.state.repo, Repo::Ready(_))
            || self.vcs_sync_operation().is_some()
        {
            return;
        }
        self.git.state.result_line = None;
        if operation.integrates_worktree() {
            self.save_vcs_worktree(
                Box::new(move |this, cx| this.enqueue_vcs_sync(operation, cx)),
                cx,
            );
        } else {
            self.enqueue_vcs_sync(operation, cx);
        }
    }

    fn enqueue_vcs_sync(&mut self, operation: SyncOperation, cx: &mut Context<Self>) {
        let Some(session) = &self.git.session else {
            return;
        };
        let pending = Pending::new(&session.repo, operation);
        let job = move |repo: &Repository, progress: &mut dyn FnMut(Progress), cancel: &Cancel| {
            run(repo, operation, progress, cancel)
        };
        let done = move |this: &mut Self, result: Result<_, SyncError>, cx: &mut Context<Self>| {
            this.vcs.sync = None;
            let (feedback, reload) =
                result.unwrap_or_else(|error| (Feedback::error(operation, error, None), false));
            if reload {
                this.refresh_vcs_documents(cx);
            }
            this.show_vcs_feedback(feedback);
        };
        let sent = if operation.integrates_worktree() {
            self.git_mutation(operation.title(), true, job, done)
        } else {
            self.git_write(operation.title(), true, job, done)
        };
        if sent {
            self.vcs.sync = Some(pending);
            cx.notify();
        }
    }

    pub(crate) fn request_cancel_vcs_sync(&mut self, cx: &mut Context<Self>) {
        if self.vcs_sync_operation().is_some()
            && let Some(pending) = &mut self.vcs.sync
        {
            pending.cancel = true;
            self.sync_vcs_cancel();
            cx.notify();
        }
    }

    pub(crate) fn sync_vcs_cancel(&mut self) {
        let Some(operation) = self.vcs_sync_operation() else {
            self.vcs.sync = None;
            return;
        };
        if self.vcs.sync.as_ref().is_some_and(|pending| pending.cancel)
            && self
                .git
                .state
                .activity
                .as_ref()
                .is_some_and(|activity| activity.cancellable && activity.title == operation.title())
        {
            self.cancel_git_write();
        }
    }

    fn show_vcs_feedback(&mut self, feedback: Feedback) {
        self.git.state.result_line = None;
        match feedback {
            Feedback::Status(text) => self.git.state.result_line = Some(text),
            Feedback::Dialog { title, body, next } => {
                if self.dialog.is_some() {
                    self.git.state.result_line = Some(format!("{title}. {body}"));
                    return;
                }
                let mut dialog = Dialog::notice(title, body);
                let target = next.map(|step| match step {
                    NextStep::UpdateProject => (Choice::UpdateProject, "Update Project"),
                    NextStep::ResolveConflicts => (Choice::ResolveConflicts, "Resolve Conflicts"),
                });
                if let Some((choice, title)) = target {
                    dialog.buttons[0].primary = false;
                    dialog.buttons.push(Button {
                        choice,
                        title,
                        primary: true,
                    });
                    dialog.focused = 1;
                }
                self.replace_dialog(Some(dialog));
            }
        }
    }

    pub(crate) fn respond_vcs_sync(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if !self
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.buttons.iter().any(|button| button.choice == choice))
        {
            return;
        }
        self.replace_dialog(None);
        match choice {
            Choice::UpdateProject => self.start_vcs_sync(SyncOperation::Update, cx),
            Choice::ResolveConflicts => self.resolve_conflicts(cx),
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn vcs_status_text(&self) -> Option<String> {
        if let Some(operation) = self.vcs_sync_operation() {
            let mut text = operation.title().to_owned();
            if let Some(activity) = self
                .git
                .state
                .activity
                .as_ref()
                .filter(|a| a.title == operation.title())
            {
                if let Some(remote) = &activity.remote {
                    text.push_str(" · ");
                    text.push_str(remote);
                }
                if let Some(phase) = &activity.phase {
                    text.push_str(" · ");
                    text.push_str(phase);
                }
                if let Some(percent) = activity.percent {
                    text.push_str(&format!(" · {percent}%"));
                }
            }
            return Some(text);
        }
        self.git.state.result_line.clone()
    }

    pub(crate) fn vcs_sync_status(&self, a: &ThemeAdapter) -> Option<impl IntoElement> {
        let text = self.vcs_status_text()?;
        Some(
            div()
                .id("vcs-sync-status")
                .debug_selector(|| "vcs-sync-status".into())
                .min_w(length(a.scales.space.step_0))
                .font_features(tabular_figures())
                .text_ellipsis()
                .child(text),
        )
    }
}

fn run(
    repo: &Repository,
    operation: SyncOperation,
    progress: &mut dyn FnMut(Progress),
    cancel: &Cancel,
) -> Result<(Feedback, bool), SyncError> {
    let mut reload = false;
    let feedback = match operation {
        SyncOperation::Fetch => Feedback::fetched(repo.fetch_all(progress, cancel)?),
        SyncOperation::Update => {
            let outcome = repo.update_project(Integrate::Merge, progress, cancel)?;
            reload = matches!(
                outcome,
                UpdateOutcome::Integrated { .. } | UpdateOutcome::Stopped(_)
            );
            Feedback::updated(outcome)
        }
        SyncOperation::Push => {
            let report = match repo.push(&PushOptions::default(), progress, cancel) {
                Err(SyncError::NoUpstream) => {
                    let remotes = repo.remotes()?;
                    let [remote] = remotes.as_slice() else {
                        return Err(SyncError::NoUpstream);
                    };
                    repo.push(
                        &PushOptions {
                            remote: Some(remote.clone()),
                            ..PushOptions::default()
                        },
                        progress,
                        cancel,
                    )?
                }
                result => result?,
            };
            Feedback::pushed(report)
        }
        SyncOperation::Pull => {
            let outcome = repo.pull(Integrate::Merge, progress, cancel)?;
            reload = matches!(
                outcome,
                UpdateOutcome::Integrated { .. } | UpdateOutcome::Stopped(_)
            );
            match outcome {
                UpdateOutcome::FetchFailed { remote, error } => {
                    Feedback::error(operation, error, Some(&remote))
                }
                outcome => Feedback::updated(outcome),
            }
        }
    };
    Ok((feedback, reload))
}
