use gpui::Context;
use std::path::Path;
use tempest_lsp::{
    lifecycle::State,
    python::{self, Configuration},
    web::ServerKind,
};
use tempest_python::tools::{self, Manager};

use crate::{foundation::Foundation, state::python::Hint};

impl Foundation {
    pub(crate) fn sync_python_language_server(&mut self, cx: &mut Context<Self>) {
        if self.web_lsp.seeded_features || self.lsp_shutdown_started {
            return;
        }
        let trust = self.python_trust();
        let ruff_bin = (trust == Some(true) && self.python.trusted_detection_ready())
            .then(|| {
                self.python
                    .model
                    .selected
                    .as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_owned)
            })
            .flatten();
        if !self.settings.ruff_enabled
            || self.lsp_environment.ruff_bin != ruff_bin
            || self.python.server_trust != trust
        {
            self.retire_web_language_server(ServerKind::Ruff, cx);
        }
        self.lsp_environment.ruff_bin = ruff_bin;
        let configuration = (trust == Some(true)
            && self.settings.python_language_server_enabled
            && self.python.trusted_detection_ready())
        .then(|| Configuration {
            interpreter: self.python.model.selected.clone(),
            ruff_enabled: self.settings.ruff_enabled,
        });
        if self.lsp_environment.python != configuration || self.python.server_trust != trust {
            self.lsp_environment.python = configuration;
            self.python.server_trust = trust;
            self.retire_web_language_server(ServerKind::Python, cx);
        }
        if !self.settings.python_language_server_enabled {
            self.retire_web_language_server(ServerKind::Python, cx);
        }
    }

    pub(crate) fn python_server_suffix(&self) -> Option<&'static str> {
        if !self.settings.python_language_server_enabled {
            return Some("disabled");
        }
        if self.python_trust() != Some(true) {
            return Some("needs trust");
        }
        match self.web_server_state(ServerKind::Python) {
            Some(State::Starting) => Some("starting"),
            Some(State::NotFound(reason)) if reason == python::MISSING => {
                Some("server not installed")
            }
            Some(State::NotFound(_) | State::Stopped(_)) => Some("failed"),
            _ => None,
        }
    }

    pub(crate) fn python_server_detail(&self) -> Option<&'static str> {
        match self.python_server_suffix() {
            Some("disabled") => Some("Python language server is disabled"),
            Some("needs trust") => Some(python::TRUST_REQUIRED),
            Some("starting") => Some("Python language server is starting"),
            Some("failed") => Some("Python language server failed to start"),
            _ => None,
        }
    }

    pub(crate) fn python_server_hint(&self) -> Option<Hint> {
        if self.python_server_suffix() != Some("server not installed") {
            return None;
        }
        let root = self.project_root.as_deref()?;
        let manager = tools::manager(root);
        let entry = self.python.model.current();
        let target = entry.and_then(|entry| entry.selectable());
        if manager == Manager::Pip && target.is_none() {
            return None;
        }
        Some(Hint {
            reason: entry.map_or_else(
                || "basedpyright is not installed".into(),
                |entry| format!("basedpyright is not installed in {}", entry.source.label()),
            ),
            command: tools::install_command(
                manager,
                "basedpyright",
                root,
                target.unwrap_or_else(|| Path::new("python3")),
            ),
        })
    }

    pub(crate) fn ruff_server_detail(&self) -> Option<&'static str> {
        if !self.settings.ruff_enabled {
            return Some("Ruff is disabled");
        }
        match self.web_server_state(ServerKind::Ruff) {
            Some(State::Starting) => Some("Ruff is starting"),
            Some(State::Ready { .. }) => Some("Ruff is running"),
            Some(State::NotFound(reason)) if reason == python::RUFF_MISSING => None,
            Some(State::NotFound(_) | State::Stopped(_)) => {
                Some("Ruff failed to start. Install Ruff 0.5.3 or newer.")
            }
            _ => None,
        }
    }

    pub(crate) fn ruff_server_hint(&self) -> Option<Hint> {
        if !self.settings.ruff_enabled
            || !matches!(
                self.web_server_state(ServerKind::Ruff),
                Some(State::NotFound(reason)) if reason == python::RUFF_MISSING
            )
        {
            return None;
        }
        let root = self.project_root.as_deref()?;
        if self.python_trust() != Some(true) {
            return Some(Hint {
                reason: "Ruff is not installed on PATH".into(),
                command: "pipx install ruff".into(),
            });
        }
        let manager = tools::manager(root);
        let entry = self.python.model.current();
        let target = entry.and_then(|entry| entry.selectable());
        Some(Hint {
            reason: entry.map_or_else(
                || python::RUFF_MISSING.into(),
                |entry| format!("Ruff is not installed in {}", entry.source.label()),
            ),
            command: if manager == Manager::Pip && target.is_none() {
                "python3 -m pip install ruff".into()
            } else {
                tools::install_command(
                    manager,
                    python::RUFF_EXECUTABLE,
                    root,
                    target.unwrap_or_else(|| Path::new("python3")),
                )
            },
        })
    }
}
