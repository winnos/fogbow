use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use futures::future::{Either, select};
use gpui::{Context, Task};
use tempest_project::DocumentKey;
use tempest_text::{Buffer, UndoGroupToken};

use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        quality_edit::{ComputedEdit, EditVersion, StepFailure},
        reformat::cleanup_changes,
        save_actions::{Outcome, State, Step, StepReport, StopReason},
        test_subject::is_script_path,
    },
};

struct Snapshot {
    buffer: Buffer,
    bookmarks: crate::state::bookmarks::Positions,
    // Disk cleanliness uses the undo identity. Staleness uses the monotonic edit version.
    history_version: u64,
    version: EditVersion,
}

impl Snapshot {
    fn capture(view: &mut Foundation, id: DocumentId) -> Option<Self> {
        let doc = view.documents.get(id)?;
        Some(Self {
            buffer: doc.buffer.as_ref()?.snapshot(),
            history_version: doc.history.version(),
            version: view.quality_edit_version(id)?,
            bookmarks: view.bookmark_save_positions(id),
        })
    }
}

pub(crate) struct Run {
    key: DocumentKey,
    snapshot: Snapshot,
    steps: Vec<Step>,
    group: Option<UndoGroupToken>,
    reports: Vec<StepReport>,
    started: Instant,
    prettier: Option<CancelPrettier>,
    active: Rc<Cell<bool>>,
    _task: Task<()>,
}

impl Run {
    fn new(
        key: DocumentKey,
        snapshot: Snapshot,
        steps: Vec<Step>,
        started: Instant,
        task: Task<()>,
    ) -> Self {
        Self {
            key,
            snapshot,
            steps,
            group: None,
            reports: Vec::new(),
            started,
            prettier: None,
            active: Rc::new(Cell::new(true)),
            _task: task,
        }
    }

    pub(crate) fn step_progress(&self, step: Step) -> (usize, usize) {
        let index = self
            .steps
            .iter()
            .position(|&planned| planned == step)
            .expect("the running step belongs to the save plan");
        (index + 1, self.steps.len())
    }
}

struct CancelPrettier(Arc<AtomicBool>);

impl Drop for CancelPrettier {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

enum Pending {
    Imports(Task<Result<(), StepFailure>>),
    Edit(Task<Result<ComputedEdit, StepFailure>>),
}

impl Foundation {
    pub(crate) fn start_save_actions(&mut self, id: DocumentId, cx: &mut Context<Self>) -> bool {
        let web = self
            .documents
            .get(id)
            .and_then(|doc| crate::state::web_lsp::primary(&doc.path))
            .map(|(kind, _)| kind);
        let steps = Step::plan(&self.settings, web);
        let Some(&step) = steps.first() else {
            return false;
        };
        let Some(key) = self
            .documents
            .get(id)
            .and_then(Document::key)
            .filter(|key| self.save_actions_blocker(id, key).is_none())
            .cloned()
        else {
            return false;
        };
        if self.rename_conflicts.contains(&id) {
            return false;
        }
        self.flush_document_syntax(id, cx);
        let Some(snapshot) = Snapshot::capture(self, id) else {
            return false;
        };
        let task = Self::spawn_save_steps(id, steps.clone(), cx);
        self.save_actions.insert(
            id,
            State::Running {
                step,
                run: Run::new(key, snapshot, steps, cx.background_executor().now(), task),
            },
        );
        cx.notify();
        true
    }

    fn spawn_save_steps(id: DocumentId, steps: Vec<Step>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            for step in steps {
                let Some(pending) = this
                    .update(cx, |view, cx| view.begin_save_step(id, step, cx))
                    .ok()
                    .flatten()
                else {
                    return;
                };
                let result = match pending {
                    Pending::Imports(task) => task.await.map(|()| None),
                    Pending::Edit(task) => task.await.map(Some),
                };
                if !this
                    .update(cx, |view, cx| view.complete_save_step(id, result, cx))
                    .unwrap_or(false)
                {
                    return;
                }
            }
            let _ = this.update(cx, |view, cx| view.finish_save_actions(id, None, cx));
        })
    }

    pub(crate) fn saving_with_actions(&self, id: DocumentId) -> bool {
        matches!(self.save_actions.get(&id), Some(State::Running { .. }))
    }

    fn save_actions_blocker(&self, id: DocumentId, key: &DocumentKey) -> Option<&'static str> {
        if self.code_quality.is_shutting_down() || self.quit_started {
            Some("the workbench is shutting down")
        } else if self.pending_project.is_some() {
            Some("the project is changing")
        } else if self.save_batch.is_some() {
            Some("another save is in progress")
        } else if self.dialog.as_ref().is_some_and(|dialog| {
            dialog.document == Some(id)
                || dialog.is_unsaved()
                    && self
                        .close_targets
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&id))
        }) {
            Some("an unsaved changes dialog opened")
        } else if self.rename.holds(id) {
            Some("an inline rename is in progress")
        } else if self.refactor_path_busy(key.path()) {
            Some("a refactor is in progress")
        } else {
            match self.documents.get(id) {
                Some(doc) if doc.key() != Some(key) => Some("the file path changed"),
                Some(doc) if doc.file.is_none() => {
                    Some("the file is unavailable or already saving")
                }
                Some(doc) if doc.read_only_reason.is_some() || doc.view.is_some() => {
                    Some("the file is no longer writable in this tab")
                }
                Some(_) => None,
                None => Some("the file closed"),
            }
        }
    }

    fn keep_save_actions(&mut self, id: DocumentId, cx: &mut Context<Self>) -> bool {
        let Some(State::Running { run, .. }) = self.save_actions.get(&id) else {
            return false;
        };
        let Some(reason) = self.save_actions_blocker(id, &run.key) else {
            return true;
        };
        stop_interrupted_save(
            self.save_actions.get_mut(&id).unwrap(),
            reason,
            cx.background_executor().now(),
        );
        cx.notify();
        false
    }

    pub(crate) fn abandon_save_actions(&mut self, id: DocumentId) {
        if self.saving_with_actions(id) {
            self.save_actions.remove(&id);
        }
    }

    pub(crate) fn sync_save_actions(&mut self) {
        if self.save_actions.is_empty() {
            return;
        }
        let mut actions = std::mem::take(&mut self.save_actions);
        actions.retain(|&id, state| {
            if self.documents.get(id).is_none() {
                return false;
            }
            if let State::Running { run, .. } = state
                && let Some(reason) = self.save_actions_blocker(id, &run.key)
            {
                stop_interrupted_save(state, reason, Instant::now());
            }
            true
        });
        self.save_actions = actions;
    }

    pub(crate) fn cancel_save_actions(&mut self, id: DocumentId, cx: &mut Context<Self>) {
        if !self.keep_save_actions(id, cx) {
            return;
        }
        let State::Running { step, run } = &self.save_actions[&id] else {
            unreachable!();
        };
        let step = *step;
        let current = self.quality_edit_is_current(id, run.snapshot.version);
        if step == Step::EslintFix {
            self.cancel_eslint_save_fix(cx);
        }
        if !current {
            self.finish_save_actions(id, Some(StopReason::FileChanged), cx);
            return;
        }
        if step == Step::Cleanup {
            return;
        }

        let cleanup = Self::spawn_save_steps(id, vec![Step::Cleanup], cx);
        if let Some(State::Running { step, run }) = self.save_actions.get_mut(&id) {
            let now = cx.background_executor().now();
            run.reports.push(StepReport {
                step: *step,
                outcome: Outcome::Stopped(StopReason::Cancelled),
                duration: now.duration_since(run.started),
            });
            run.active.set(false);
            run.prettier = None;
            run._task = cleanup;
            run.started = now;
            *step = Step::Cleanup;
        }
        cx.notify();
    }

    fn begin_save_step(
        &mut self,
        id: DocumentId,
        step: Step,
        cx: &mut Context<Self>,
    ) -> Option<Pending> {
        if !self.keep_save_actions(id, cx) {
            return None;
        }
        let State::Running { step: current, run } = self.save_actions.get_mut(&id)? else {
            return None;
        };
        *current = step;
        run.started = cx.background_executor().now();
        let version = run.snapshot.version;
        if !self.quality_edit_is_current(id, version) {
            self.finish_save_actions(id, Some(StopReason::FileChanged), cx);
            return None;
        }
        cx.notify();
        if step != Step::Cleanup
            && step != Step::StylelintFix
            && self.documents.get(id).is_some_and(|doc| {
                !(is_script_path(&doc.path)
                    || step == Step::Reformat
                        && crate::state::web_lsp::primary(&doc.path).is_some())
            })
        {
            return Some(Pending::Edit(Task::ready(Ok(ComputedEdit::new(
                version,
                Vec::new(),
            )))));
        }
        match step {
            Step::OptimizeImports => {
                let State::Running { run, .. } = &self.save_actions[&id] else {
                    unreachable!();
                };
                let active = Rc::downgrade(&run.active);
                let permit = active.clone();
                let key = run.key.clone();
                // The import command applies both passes itself, so guard each of its applies.
                let task = self.organize_imports_while(
                    id,
                    cx,
                    move |view| {
                        permit.upgrade().is_some_and(|active| active.get())
                            && view.save_actions_blocker(id, &key).is_none()
                    },
                    move |view, group| view.record_save_edit(id, Some(group)),
                );
                let timeout = cx
                    .background_executor()
                    .timer(self.lsp_environment.request_timeout);
                Some(Pending::Imports(cx.spawn(
                    async move |_, _| match select(task, timeout).await {
                        Either::Left((result, _)) => result,
                        Either::Right(_) => {
                            if let Some(active) = active.upgrade() {
                                active.set(false);
                            }
                            Err(StepFailure::Failed("Optimize Imports timed out".into()))
                        }
                    },
                )))
            }
            Step::EslintFix => {
                let task = self.eslint_fix_edit(id, cx);
                let timeout = cx.background_executor().timer(crate::eslint::FIX_LIMIT);
                Some(Pending::Edit(cx.spawn(
                    async move |_, _| match select(task, timeout).await {
                        Either::Left((edit, _)) => edit,
                        Either::Right(_) => Err(StepFailure::Failed("ESLint fix timed out".into())),
                    },
                )))
            }
            Step::StylelintFix => Some(Pending::Edit(self.stylelint_fix_edit(id, cx))),
            Step::Reformat => {
                let (task, cancel) = self.format_save_edit(id, cx);
                if let Some(State::Running { run, .. }) = self.save_actions.get_mut(&id) {
                    run.prettier = cancel.map(CancelPrettier);
                }
                Some(Pending::Edit(task))
            }
            Step::Cleanup => {
                let doc = self.documents.get(id)?;
                let Some((snapshot, config)) = doc.server_snapshot().zip(doc.editorconfig.clone())
                else {
                    return Some(Pending::Edit(Task::ready(Ok(ComputedEdit::new(
                        version,
                        Vec::new(),
                    )))));
                };
                Some(Pending::Edit(cx.background_executor().spawn(async move {
                    Ok(ComputedEdit::new(
                        version,
                        cleanup_changes(&snapshot.to_string(), &config),
                    ))
                })))
            }
        }
    }

    fn record_save_edit(&mut self, id: DocumentId, group: Option<UndoGroupToken>) {
        if let Some(snapshot) = Snapshot::capture(self, id)
            && let Some(State::Running { run, .. }) = self.save_actions.get_mut(&id)
        {
            run.snapshot = snapshot;
            run.group = group;
        }
    }

    fn complete_save_step(
        &mut self,
        id: DocumentId,
        result: Result<Option<ComputedEdit>, StepFailure>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.keep_save_actions(id, cx) {
            return false;
        }
        let State::Running { step, run } = &self.save_actions[&id] else {
            unreachable!();
        };
        let step = *step;
        let duration = cx.background_executor().now().duration_since(run.started);
        let group = run.group;
        if !self.quality_edit_is_current(id, run.snapshot.version) {
            self.finish_save_actions(id, Some(StopReason::FileChanged), cx);
            return false;
        }
        let outcome = match result {
            Ok(None) if group.is_some() => Outcome::Applied,
            Ok(Some(edit)) if edit.has_changes() => {
                match self.apply_joined_quality_edit(id, edit, group, cx) {
                    Ok(next) if next != group => {
                        self.record_save_edit(id, next);
                        Outcome::Applied
                    }
                    Ok(_) => Outcome::Unchanged,
                    Err(error) => failure(error),
                }
            }
            Ok(_) => Outcome::Unchanged,
            Err(error) => failure(error),
        };
        if let Some(State::Running { run, .. }) = self.save_actions.get_mut(&id) {
            run.prettier = None;
            run.reports.push(StepReport {
                step,
                outcome,
                duration,
            });
        }
        true
    }

    fn finish_save_actions(
        &mut self,
        id: DocumentId,
        stop: Option<StopReason>,
        cx: &mut Context<Self>,
    ) {
        if !self.keep_save_actions(id, cx) {
            return;
        }
        let Some(State::Running { step, run }) = self.save_actions.remove(&id) else {
            return;
        };
        let Run {
            snapshot,
            mut reports,
            started,
            prettier,
            active,
            _task,
            ..
        } = run;
        drop((prettier, active, _task));
        if let Some(reason) = stop {
            let duration = cx.background_executor().now().duration_since(started);
            reports.push(StepReport {
                step,
                outcome: Outcome::Stopped(reason),
                duration,
            });
        }
        self.save_actions.insert(id, State::Done { reports });
        self.write_save_actions(
            id,
            snapshot.buffer,
            snapshot.history_version,
            snapshot.bookmarks,
            cx,
        );
        cx.notify();
    }
}

fn stop_interrupted_save(state: &mut State<Run>, reason: &'static str, now: Instant) {
    let State::Running { step, run } = state else {
        return;
    };
    let mut reports = std::mem::take(&mut run.reports);
    reports.push(StepReport {
        step: *step,
        outcome: Outcome::Stopped(StopReason::Interrupted(reason)),
        duration: now.saturating_duration_since(run.started),
    });
    *state = State::Done { reports };
}

fn failure(error: StepFailure) -> Outcome {
    match error {
        StepFailure::Unavailable(reason) => Outcome::Skipped(reason),
        StepFailure::Failed(reason) => Outcome::Failed(reason),
        StepFailure::Stale => Outcome::Failed("The tool no longer has a current response".into()),
        StepFailure::NotApplicable(_) => Outcome::Unchanged,
    }
}

#[cfg(all(test, unix))]
#[path = "save_actions_tests.rs"]
mod tests;

impl Foundation {
    pub(crate) fn clear_save_actions_report(&mut self, id: DocumentId) {
        if matches!(self.save_actions.get(&id), Some(State::Done { .. })) {
            self.save_actions.remove(&id);
        }
    }

    pub(crate) fn inject_running_save_actions_scene(
        &mut self,
        id: DocumentId,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.documents.get(id).and_then(Document::key).cloned() else {
            return;
        };
        let Some(snapshot) = Snapshot::capture(self, id) else {
            return;
        };
        self.save_actions.insert(
            id,
            State::Running {
                step: Step::Reformat,
                run: Run::new(
                    key,
                    snapshot,
                    vec![
                        Step::OptimizeImports,
                        Step::EslintFix,
                        Step::Reformat,
                        Step::Cleanup,
                    ],
                    cx.background_executor().now(),
                    Task::ready(()),
                ),
            },
        );
        cx.notify();
    }
}
