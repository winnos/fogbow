//! Angular project detection and routing for the secondary web session.

use crate::{
    foundation::Foundation,
    state::{
        documents::{Document, DocumentId},
        framework_detect::Detection,
    },
    tree::{PackageManifestChanged, ProjectFilesChanged, ProjectTree},
    web_completion::Target,
};
use fogbow_lsp::web::ServerKind;
use fogbow_syntax::angular_templates;
use futures::future::{Either, select};
use gpui::{BackgroundExecutor, Context, Entity, Task};
use std::path::Path;

pub(crate) async fn receive_secondary(
    incoming: crate::web_lsp::Incoming,
    bounded: bool,
    executor: &BackgroundExecutor,
) -> Option<crate::state::lsp::Answer> {
    let reply = if bounded {
        match select(
            incoming,
            executor.timer(std::time::Duration::from_millis(250)),
        )
        .await
        {
            Either::Left((reply, _)) => reply,
            Either::Right(_) => return None,
        }
    } else {
        incoming.await
    };
    reply.ok()?.ok()
}

pub(crate) fn language(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()? {
        "ts" => Some("typescript"),
        "html" => Some("html"),
        _ => None,
    }
}

pub(crate) fn inline_position(doc: &Document, byte: usize) -> bool {
    doc.path
        .extension()
        .is_some_and(|extension| extension == "ts")
        && doc
            .syntax
            .tree(doc.version)
            .zip(doc.buffer.as_ref())
            .is_some_and(|(tree, buffer)| angular_templates::contains(tree, buffer, byte))
}

fn resource_position(doc: &Document, byte: usize) -> bool {
    doc.syntax
        .tree(doc.version)
        .zip(doc.buffer.as_ref())
        .is_some_and(|(tree, buffer)| angular_templates::resource_at(tree, buffer, byte))
}

#[derive(Default)]
pub(crate) struct RunTargetRefresh {
    dirty: bool,
    task: Option<Task<()>>,
}

impl Foundation {
    pub(crate) fn attach_angular_detection(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        self.web_lsp.angular = Detection::default();
        self.web_lsp.angular_scan = None;
        self.angular_run_refresh = RunTargetRefresh::default();
        cx.subscribe(project, |this, project, _: &PackageManifestChanged, cx| {
            if this.project.as_ref() == Some(&project) {
                this.invalidate_angular_detection();
                this.refresh_angular_run_targets(None, cx);
            }
        })
        .detach();
        cx.subscribe(project, |this, project, event: &ProjectFilesChanged, cx| {
            if this.project.as_ref() != Some(&project) {
                return;
            }
            let refresh = event.0.iter().any(|change| {
                change
                    .path
                    .file_name()
                    .is_some_and(|name| name == "angular.json")
            });
            let detection_changed = event.0.iter().any(|change| {
                fogbow_project::legacy::is_config_path(&change.path, fogbow_frameworks::CONFIG_PATH)
            });
            if detection_changed {
                this.invalidate_angular_detection();
            }
            if refresh || detection_changed {
                this.refresh_angular_run_targets(None, cx);
            }
        })
        .detach();
    }

    pub(crate) fn refresh_angular_run_targets(
        &mut self,
        packages: Option<Vec<fogbow_run::Package>>,
        cx: &mut Context<Self>,
    ) {
        if self.power_save() {
            self.angular_run_refresh.dirty = true;
        } else {
            self.start_angular_run_refresh(packages, false, cx);
        }
    }

    pub(crate) fn refresh_pending_angular_run_targets(
        &mut self,
        refresh_selector: bool,
        cx: &mut Context<Self>,
    ) {
        if self.angular_run_refresh.dirty {
            self.start_angular_run_refresh(None, refresh_selector, cx);
        }
    }

    fn start_angular_run_refresh(
        &mut self,
        packages: Option<Vec<fogbow_run::Package>>,
        refresh_selector: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        self.angular_run_refresh.dirty = false;
        let job = cx.background_executor().spawn(async move {
            let packages = packages.unwrap_or_else(|| fogbow_run::discover_scripts(&root));
            fogbow_run::discover_angular_targets(&root, &packages)
        });
        self.angular_run_refresh.task = Some(cx.spawn(async move |this, cx| {
            let targets = job.await;
            let _ = this.update(cx, |this, cx| {
                this.angular_run_refresh.task = None;
                let reopen_selector = refresh_selector && this.run_menu_target;
                this.replace_angular_run_targets(targets, cx);
                if reopen_selector && !this.run_menu_target {
                    this.toggle_run_menu(cx);
                }
                this.sync_language_server(cx);
                cx.notify();
            });
        }));
    }

    fn invalidate_angular_detection(&mut self) {
        self.web_lsp.angular = Detection::default();
    }

    pub(crate) fn sync_angular_detection(&mut self, cx: &mut Context<Self>) {
        if self.power_save() || self.project_switch_waiting {
            return;
        }
        self.refresh_pending_angular_run_targets(false, cx);
        if self.web_lsp.seeded_features || self.web_lsp.angular_scan.is_some() {
            return;
        }
        let Some(root) = self.project_root.clone() else {
            return;
        };
        let paths: Vec<_> = self
            .documents
            .tabs
            .iter()
            .filter(|doc| {
                doc.key().is_some() && self.web_lsp.angular.needs_classification(&doc.path)
            })
            .map(|doc| doc.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let job = cx
            .background_executor()
            .spawn(async move { Detection::classify(&root, paths) });
        self.web_lsp.angular_scan = Some(cx.spawn(async move |this, cx| {
            let detection = job.await;
            let _ = this.update(cx, |this, cx| {
                this.web_lsp.angular_scan = None;
                this.web_lsp.angular.extend(detection);
                this.sync_language_server(cx);
                cx.notify();
            });
        }));
    }

    pub(crate) fn angular_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let doc = self.documents.get(id)?;
        if self.server_trust() != Some(true)
            || !self.settings.angular_language_server
            || !self.web_lsp.angular.angular(&doc.path)
        {
            return None;
        }
        let (session, connection, key, server) =
            self.web_document_server_for(id, ServerKind::Angular)?;
        Some(Target::new(
            session,
            connection,
            key,
            Some((server, connection.generation)),
        ))
    }

    pub(crate) fn inline_angular_target(&self, id: DocumentId, byte: usize) -> Option<Target<'_>> {
        let target = self.angular_target(id)?;
        inline_position(self.documents.get(id)?, byte).then_some(target)
    }

    pub(crate) fn external_angular_target(&self, id: DocumentId) -> Option<Target<'_>> {
        (language(&self.documents.get(id)?.path) == Some("html"))
            .then(|| self.angular_target(id))
            .flatten()
    }

    pub(crate) fn angular_definition_target(&self, id: DocumentId) -> Option<Target<'_>> {
        let target = self.angular_target(id)?;
        let doc = self.documents.get(id)?;
        let byte = doc.selections.selections[0].head;
        (language(&doc.path) == Some("html")
            || inline_position(doc, byte)
            || resource_position(doc, byte))
        .then_some(target)
    }
}

#[cfg(test)]
#[path = "angular_tests.rs"]
mod angular_tests;
