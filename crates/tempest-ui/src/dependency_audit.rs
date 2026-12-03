use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use futures::channel::oneshot;
use gpui::{
    App, Context, Div, EntityId, PromptButton, PromptLevel, Stateful, Subscription, Window,
    prelude::*,
};
use tempest_audit::{AuditRequest, Relation, audit_cancellable};
use tempest_npm::{
    Lockfile,
    advisories::{Advisory, Report, Store},
};

use crate::{
    actions,
    foundation::Foundation,
    state::{
        actions::{ActionContext, ActionId},
        dialog::Dialog,
    },
};

pub(crate) fn register(
    el: Stateful<Div>,
    context: &ActionContext,
    cx: &Context<Foundation>,
) -> Stateful<Div> {
    el.when(
        ActionId::CheckDependencyVulnerabilities
            .spec()
            .enabled(context, true),
        |el| {
            el.on_action(cx.listener(
                |this, _: &actions::CheckDependencyVulnerabilities, window, cx| {
                    this.confirm_dependency_audit(window, cx);
                },
            ))
        },
    )
}

struct Request {
    root: PathBuf,
    manifest: PathBuf,
    trust_directory: PathBuf,
    path_env: OsString,
    cache_dir: PathBuf,
}

impl Request {
    fn check(&self, cancelled: &AtomicBool) -> Result<usize, String> {
        let package_dir = self.manifest.parent().expect("package directory");
        // Bind the results to the lockfile that existed when the check started.
        let lockfile = Lockfile::for_audit(&self.root, package_dir);
        let report = audit_cancellable(
            AuditRequest {
                project_root: &self.root,
                package_dir,
                trust_directory: &self.trust_directory,
                path_env: &self.path_env,
            },
            cancelled,
        )
        .map_err(|error| error.to_string())?;
        let lockfile = lockfile
            .ok_or("Could not save dependency check results without a project lockfile.")?;
        let advisories = report
            .findings
            .iter()
            .flat_map(|finding| {
                finding
                    .hits
                    .iter()
                    .filter(|hit| hit.relation == Some(Relation::Direct))
                    .map(|hit| Advisory {
                        package: finding.dependency.name.clone(),
                        vulnerable_range: hit.advisory.vulnerable_range.clone(),
                        id: hit.advisory.id.clone(),
                        severity: format!("{:?}", hit.advisory.severity).to_ascii_lowercase(),
                    })
            })
            .collect();
        if cancelled.load(Ordering::Acquire) {
            return Err("Dependency check was cancelled.".into());
        }
        let cached = Report::new(
            SystemTime::now(),
            advisories,
            report.findings.iter().map(|finding| {
                let dependency = &finding.dependency;
                (dependency.name.as_str(), dependency.declared.as_str())
            }),
        );
        Store::new(&self.cache_dir)
            .save(&self.manifest, &lockfile, &cached)
            .map_err(|error| format!("Could not save dependency check results. {error}"))?;
        Ok(report.findings.len())
    }
}

#[derive(Default)]
pub(crate) struct ManifestAvailability {
    listing: Option<(EntityId, Subscription)>,
    root_listed: bool,
}

impl Foundation {
    pub(crate) fn sync_dependency_audit_availability(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.as_ref() else {
            self.npm_hints.audit_manifest = ManifestAvailability::default();
            return;
        };
        if self
            .npm_hints
            .audit_manifest
            .listing
            .as_ref()
            .is_some_and(|(current, _)| *current == project.entity_id())
        {
            return;
        }
        let listing = cx.observe(project, |this, project, cx| {
            if this.project.as_ref() == Some(&project) {
                let listed = this.root_dependency_manifest_listed(cx);
                if this.npm_hints.audit_manifest.root_listed != listed {
                    this.npm_hints.audit_manifest.root_listed = listed;
                    cx.notify();
                }
            }
        });
        self.npm_hints.audit_manifest = ManifestAvailability {
            listing: Some((project.entity_id(), listing)),
            root_listed: self.root_dependency_manifest_listed(cx),
        };
    }

    fn root_dependency_manifest_listed(&self, cx: &App) -> bool {
        let (Some(project), Some(root)) = (&self.project, &self.project_root) else {
            return false;
        };
        let tree = &project.read(cx).state;
        tree.key_for_path(&root.join("package.json"))
            .and_then(|key| tree.row_for_key(&key))
            .is_some_and(|entry| !entry.is_dir)
    }

    fn active_dependency_manifest(&self, root: &Path) -> Option<&Path> {
        self.documents
            .active()
            .filter(|doc| !doc.is_diff())
            .and_then(|doc| doc.key())
            .map(|key| key.path())
            .filter(|path| path.starts_with(root) && path.ends_with("package.json"))
    }

    pub(crate) fn can_check_dependency_vulnerabilities(&self) -> bool {
        self.server_trust() == Some(true)
            && self.project_switch_idle()
            && !self.code_quality.is_shutting_down()
            && !self.code_quality.dependency_audit_pending
            && self
                .canonical_file_operation_root
                .as_deref()
                .is_some_and(|root| {
                    self.active_dependency_manifest(root).is_some()
                        || self.npm_hints.audit_manifest.root_listed
                })
    }

    fn confirm_dependency_audit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_check_dependency_vulnerabilities() {
            return;
        }
        let (Some(root), Some(trust), Some(sources)) = (
            self.canonical_file_operation_root.clone(),
            self.folder_trust.as_ref(),
            self.npm_sources(),
        ) else {
            return;
        };
        let manifest = self
            .active_dependency_manifest(&root)
            .map_or_else(|| root.join("package.json"), Path::to_owned);
        if !manifest
            .canonicalize()
            .is_ok_and(|path| path.starts_with(&root) && path.is_file())
        {
            return;
        }
        let detail = format!(
            "Tempest runs the project's package manager for {}. It contacts the configured registry and may send dependency names and versions.",
            manifest.strip_prefix(&root).unwrap_or(&manifest).display()
        );
        let request = Request {
            root,
            manifest,
            trust_directory: trust.store().directory().to_owned(),
            path_env: self.lsp_environment.path.clone(),
            cache_dir: sources.cache_dir,
        };
        self.code_quality.dependency_audit_pending = true;
        let answer = window.prompt(
            PromptLevel::Info,
            ActionId::CheckDependencyVulnerabilities.spec().title,
            Some(&detail),
            &[PromptButton::cancel("Cancel"), PromptButton::ok("Run")],
            cx,
        );
        cx.spawn(async move |this, cx| {
            let approved = answer.await == Ok(1);
            let _ = this.update(cx, |this, cx| {
                if approved
                    && this.server_trust() == Some(true)
                    && this.project_switch_idle()
                    && !this.code_quality.is_shutting_down()
                    && this.canonical_file_operation_root.as_ref() == Some(&request.root)
                {
                    this.start_dependency_audit(request, cx);
                } else {
                    this.code_quality.dependency_audit_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn start_dependency_audit(&mut self, request: Request, cx: &mut Context<Self>) {
        let (cancel, finished) = self.code_quality.register();
        let worker_cancel = cancel.clone();
        let manifest = request.manifest.clone();
        let (send, receive) = oneshot::channel();
        // The quit hook can await process reaping without polling the UI executor.
        let worker = std::thread::Builder::new()
            .name("tempest-dependency-audit".into())
            .spawn(move || {
                let result = request.check(&worker_cancel);
                let _ = finished.send(());
                let _ = send.send(result);
            });
        let worker = match worker {
            Ok(worker) => worker,
            Err(error) => {
                self.finish_dependency_audit(&manifest, Err(error.to_string()), cx);
                return;
            }
        };
        cx.spawn(async move |this, cx| {
            let result = receive
                .await
                .unwrap_or_else(|_| Err("The dependency check stopped unexpectedly.".into()));
            let _ = worker.join();
            if !cancel.load(Ordering::Acquire) {
                let _ = this.update(cx, |this, cx| {
                    this.finish_dependency_audit(&manifest, result, cx);
                });
            }
        })
        .detach();
    }

    fn finish_dependency_audit(
        &mut self,
        manifest: &Path,
        result: Result<usize, String>,
        cx: &mut Context<Self>,
    ) {
        self.code_quality.dependency_audit_pending = false;
        if self.code_quality.is_shutting_down() {
            return;
        }
        let (title, message) = match result {
            Ok(count) => {
                let document = self
                    .documents
                    .tabs
                    .iter()
                    .find(|doc| self.npm_document_path(doc) == Some(manifest))
                    .map(|doc| doc.id);
                if let Some(document) = document {
                    if self.documents.active == Some(document) {
                        self.stop_hover_documentation();
                        self.close_intentions(cx);
                    }
                    self.refresh_npm_hints(document, cx);
                }
                let message = if count == 1 {
                    "1 declared dependency has advisories.".into()
                } else {
                    format!("{count} declared dependencies have advisories.")
                };
                ("Dependency check complete", message)
            }
            Err(error) => ("Dependency check failed", error),
        };
        if self.dialog.is_none() {
            self.replace_dialog(Some(Dialog::notice(title.into(), message)));
            cx.notify();
        } else {
            self.quality_notice(message, cx);
        }
    }
}
