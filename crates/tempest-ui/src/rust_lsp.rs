use crate::{
    run_environment::Lookup,
    state::{
        lsp::{Command, Environment, Event, Session},
        rust_settings,
        settings::Settings,
    },
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use tempest_lsp::rust;
use tokio::sync::mpsc;

pub(crate) fn start(
    root: PathBuf,
    trusted: bool,
    environment: Environment,
    login_path: Option<Lookup>,
    settings: tempest_lsp::rust::Settings,
    diagnostics: bool,
) -> (Session, mpsc::UnboundedReceiver<Event>) {
    Session::start_rust(
        root,
        trusted,
        environment,
        login_path,
        settings,
        diagnostics,
    )
}

pub(crate) fn pause_flycheck(session: &Session, generation: u64) {
    for method in [
        "rust-analyzer/cancelFlycheck",
        "rust-analyzer/clearFlycheck",
    ] {
        session.send(Command::Notify {
            method,
            params: Value::Null,
            generation,
        });
    }
}

pub(crate) fn run_flycheck(session: &Session, generation: u64) {
    session.send(Command::Notify {
        method: "rust-analyzer/runFlycheck",
        params: json!({"textDocument": null}),
        generation,
    });
}

#[derive(Default)]
pub(crate) struct LinkedProjects(BTreeSet<PathBuf>);

impl LinkedProjects {
    pub(crate) fn attach(&mut self, root: &Path, file: &Path) -> bool {
        rust::linked_manifest(root, file).is_some_and(|manifest| self.0.insert(manifest))
    }

    pub(crate) fn configure(
        &self,
        session: &Session,
        root: Option<&Path>,
        settings: &Settings,
        diagnostics: bool,
    ) {
        let mut settings = rust_settings::analyzer(settings);
        if let Some(root) = root.filter(|_| !self.0.is_empty()) {
            // A non-empty linkedProjects replaces rust-analyzer's automatic discovery.
            let mut projects = self.0.clone();
            projects.extend(rust::discovered_manifests(root));
            settings.linked_projects = projects.into_iter().collect();
        }
        session.send(Command::ConfigureWeb(rust::settings(
            &settings,
            diagnostics,
        )));
    }
}
