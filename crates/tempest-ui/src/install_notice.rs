//! Project-scoped install notice evaluation, actions, and Run completion.

use std::path::{Path, PathBuf};

use futures::{FutureExt, future::Shared};
use gpui::{AppContext, Context, Div, EntityId, Global, Stateful, Task, Window, prelude::*};
use tempest_process::ExitStatus;
use tempest_project::ProjectChange;
use tempest_run::{
    Target, detect,
    install::{Freshness, NoticeState, fingerprint, freshness, install_line, is_input},
};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        install_notice::{Assessment, Shown, decide},
        runs::{Identity, RunId, State as RunState},
    },
};

pub struct Armed;
impl Global for Armed {}

// Disk writes survive a project switch, and the next view loads them in order.
#[derive(Default)]
struct Writes(Option<Shared<Task<()>>>);
impl Global for Writes {}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    project: EntityId,
    root: PathBuf,
    support: PathBuf,
}

#[derive(Default)]
pub(crate) struct State {
    scope: Option<Scope>,
    assessment: Option<Assessment>,
    saved: Option<NoticeState>,
    check: Option<Task<()>>,
    launching: bool,
    run: Option<RunId>,
    suppress: bool,
    record_install: bool,
    #[cfg(test)]
    pub(crate) completed_checks: usize,
}

#[derive(PartialEq, Eq)]
enum CheckCause {
    Refresh,
    InstallExit,
}

struct Scan {
    assessment: Option<Assessment>,
    saved: Option<NoticeState>,
}

impl Scope {
    fn scan(&self, load_saved: bool, cx: &Context<Foundation>) -> Task<Scan> {
        let Self { root, support, .. } = self.clone();
        let write = cx
            .try_global::<Writes>()
            .and_then(|writes| writes.0.clone());
        cx.background_spawn(async move {
            let detected = detect(&root, &root);
            let assessment = fingerprint(&root, detected)
                .ok()
                .map(|fingerprint| Assessment {
                    detected,
                    freshness: freshness(&root, detected),
                    fingerprint,
                });
            let saved = if load_saved {
                if let Some(write) = write {
                    write.await;
                }
                Some(NoticeState::load(&support, &root))
            } else {
                None
            };
            Scan { assessment, saved }
        })
    }

    fn save(&self, saved: NoticeState, cx: &mut Context<Foundation>) {
        let Self { root, support, .. } = self.clone();
        let previous = cx.default_global::<Writes>().0.take();
        let write = cx
            .background_spawn(async move {
                if let Some(previous) = previous {
                    previous.await;
                }
                if let Err(error) = saved.save(&support, &root) {
                    log::warn!("Could not save the install notice state: {error}");
                }
            })
            .shared();
        cx.default_global::<Writes>().0 = Some(write);
    }
}

impl Foundation {
    fn install_scope(&self) -> Option<Scope> {
        if self.server_trust() != Some(true) || self.project_switch_waiting || self.quit_started {
            return None;
        }
        Some(Scope {
            project: self.project.as_ref()?.entity_id(),
            root: self.canonical_file_operation_root.clone()?,
            support: self.git.trust_directory()?.to_owned(),
        })
    }

    fn install_enabled(&self, cx: &Context<Self>) -> bool {
        cx.has_global::<Armed>() && !self.code_quality.is_shutting_down()
    }

    pub(crate) fn sync_install_notice(&mut self, cx: &mut Context<Self>) {
        if !self.install_enabled(cx) {
            return;
        }
        let scope = self.install_scope();
        if self.runs.install.scope != scope {
            self.runs.install = State {
                scope,
                ..State::default()
            };
            self.check_install_notice(CheckCause::Refresh, cx);
        }
    }

    pub(crate) fn install_inputs_changed(
        &mut self,
        changes: &[ProjectChange],
        cx: &mut Context<Self>,
    ) {
        // The tree emits PackageManifestChanged for manifest changes and rescans.
        if changes.iter().any(|change| {
            change.path != Path::new("package.json") && is_input(Path::new(""), &change.path)
        }) {
            self.refresh_install_notice(cx);
        }
    }

    pub(crate) fn refresh_install_notice(&mut self, cx: &mut Context<Self>) {
        if !self.install_enabled(cx) {
            return;
        }
        if self.runs.install.scope != self.install_scope() {
            self.sync_install_notice(cx);
        } else if !self.runs.install.launching && !self.install_running() {
            self.check_install_notice(CheckCause::Refresh, cx);
        }
    }

    fn check_install_notice(&mut self, cause: CheckCause, cx: &mut Context<Self>) {
        let Some(scope) = self.runs.install.scope.clone() else {
            return;
        };
        let scan = scope.scan(self.runs.install.saved.is_none(), cx);
        self.runs.install.check = Some(cx.spawn(async move |this, cx| {
            let scan = scan.await;
            let _ = this.update(cx, |this, cx| {
                if this.install_enabled(cx)
                    && this.install_scope().as_ref() == Some(&scope)
                    && !this.install_running()
                {
                    this.apply_install_scan(&scope, scan, cause, cx);
                }
            });
        }));
    }

    fn apply_install_scan(
        &mut self,
        scope: &Scope,
        scan: Scan,
        cause: CheckCause,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.runs.install;
        state.check = None;
        state.launching = false;
        #[cfg(test)]
        {
            state.completed_checks += 1;
        }
        if state.saved.is_none() {
            state.saved = scan.saved;
        }
        let saved = state.saved.get_or_insert_with(NoticeState::default);
        state.assessment = scan.assessment;

        let installed = std::mem::take(&mut state.record_install);
        if installed || cause == CheckCause::Refresh {
            state.suppress = false;
        }
        if let Some(assessment) = &state.assessment
            && (installed || !state.suppress && assessment.freshness == Freshness::Fresh)
            && saved.installed.as_ref() != Some(&assessment.fingerprint)
        {
            saved.installed = Some(assessment.fingerprint.clone());
            scope.save(saved.clone(), cx);
        }
        cx.notify();
    }

    fn install_running(&self) -> bool {
        self.runs
            .install
            .run
            .and_then(|id| self.runs.model.get(id))
            .is_some_and(|run| run.state.can_stop() || run.state == RunState::Stopping)
    }

    fn install_available(&self) -> bool {
        let state = &self.runs.install;
        self.can_start_run()
            && !self.code_quality.is_shutting_down()
            && !state.launching
            && !self.install_running()
            && state
                .assessment
                .as_ref()
                .zip(state.saved.as_ref())
                .is_some_and(|(assessment, saved)| assessment.requires_install(saved))
    }

    pub(crate) fn install_notice(&self) -> Shown {
        let state = &self.runs.install;
        match (&state.assessment, &state.saved) {
            (Some(assessment), Some(saved)) => decide(
                assessment,
                saved,
                self.server_trust() == Some(true) && !self.code_quality.is_shutting_down(),
                self.install_running(),
                state.suppress,
            ),
            _ => Shown::Hidden,
        }
    }

    pub(crate) fn run_install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_install_notice(cx);
        if !self.install_enabled(cx) || !self.install_available() {
            return;
        }
        self.clear_menu(cx);
        let state = &mut self.runs.install;
        let scope = state.scope.clone().unwrap();
        let scan = scope.scan(false, cx);
        state.launching = true;
        state.check = Some(cx.spawn_in(window, async move |this, cx| {
            let scan = scan.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.install_enabled(cx) || this.install_scope().as_ref() != Some(&scope) {
                    return;
                }
                this.apply_install_scan(&scope, scan, CheckCause::Refresh, cx);
                if !this.install_available() {
                    return;
                }
                let Some(assessment) = &this.runs.install.assessment else {
                    return;
                };
                let line = install_line(assessment.detected.manager);
                let target = Target::Command {
                    line: line.into(),
                    cwd: scope.root,
                };
                if let Some(id) = this.start_run(Identity::from(&target), line, target, window, cx)
                {
                    this.runs.install.run = Some(id);
                    this.runs.install.suppress = true;
                }
            });
        }));
        cx.notify();
    }

    pub(crate) fn dismiss_install_notice(&mut self, cx: &mut Context<Self>) {
        self.sync_install_notice(cx);
        if !self.install_enabled(cx) || self.install_notice() == Shown::Hidden {
            return;
        }
        let state = &mut self.runs.install;
        let saved = state.saved.as_mut().unwrap();
        saved.dismissed = Some(state.assessment.as_ref().unwrap().fingerprint.clone());
        state.scope.as_ref().unwrap().save(saved.clone(), cx);
        cx.notify();
    }

    pub(crate) fn finish_install(&mut self, id: RunId, result: &RunState, cx: &mut Context<Self>) {
        if self.runs.install.run == Some(id)
            && self.install_enabled(cx)
            && self.runs.install.scope == self.install_scope()
        {
            self.runs.install.suppress = true;
            self.runs.install.record_install = *result == RunState::Exited(ExitStatus::Code(0));
            self.check_install_notice(CheckCause::InstallExit, cx);
        }
    }

    pub(crate) fn install_action_context(&self, context: &mut ActionContext) {
        context.install_available = self.install_available();
        context.install_notice = self.install_notice() != Shown::Hidden;
    }
}

pub(crate) fn register(
    node: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    node.when(ActionId::RunInstall.spec().enabled(context, true), |node| {
        node.on_action(
            cx.listener(|this, _: &actions::RunInstall, window, cx| this.run_install(window, cx)),
        )
    })
    .when(
        ActionId::DismissInstallNotice.spec().enabled(context, true),
        |node| {
            node.on_action(
                cx.listener(|this, _: &actions::DismissInstallNotice, _, cx| {
                    this.dismiss_install_notice(cx)
                }),
            )
        },
    )
}
