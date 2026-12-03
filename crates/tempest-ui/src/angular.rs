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
use futures::future::{Either, select};
use gpui::{BackgroundExecutor, Context, Entity};
use std::path::Path;
use tempest_lsp::web::ServerKind;
use tempest_syntax::angular_templates;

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

impl Foundation {
    pub(crate) fn attach_angular_detection(
        &mut self,
        project: &Entity<ProjectTree>,
        cx: &mut Context<Self>,
    ) {
        self.web_lsp.angular = Detection::default();
        self.web_lsp.angular_scan = None;
        cx.subscribe(project, |this, project, _: &PackageManifestChanged, cx| {
            if this.project.as_ref() == Some(&project) {
                this.invalidate_angular_detection(cx);
            }
        })
        .detach();
        cx.subscribe(project, |this, project, event: &ProjectFilesChanged, cx| {
            if this.project.as_ref() == Some(&project)
                && event
                    .0
                    .iter()
                    .any(|change| change.path == Path::new(tempest_frameworks::CONFIG_PATH))
            {
                this.invalidate_angular_detection(cx);
            }
        })
        .detach();
    }

    fn invalidate_angular_detection(&mut self, cx: &mut Context<Self>) {
        self.web_lsp.angular = Detection::default();
        self.web_lsp.angular_scan = None;
        self.sync_language_server(cx);
        cx.notify();
    }

    pub(crate) fn sync_angular_detection(&mut self, cx: &mut Context<Self>) {
        if self.power_save()
            || self.project_switch_waiting
            || self.web_lsp.seeded_features
            || self.web_lsp.angular_scan.is_some()
        {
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
