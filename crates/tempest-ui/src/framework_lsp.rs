use crate::{
    foundation::Foundation,
    state::settings::Settings,
    web_status::{server_detail, server_name},
};
use gpui::Context;
use tempest_lsp::{
    discovery::Discovery,
    framework,
    web::{self, ServerKind},
};

pub(crate) const KINDS: [ServerKind; 3] =
    [ServerKind::Vue, ServerKind::Angular, ServerKind::Svelte];

pub(crate) fn setting(settings: &Settings, kind: ServerKind) -> bool {
    match kind {
        ServerKind::Vue => settings.vue_language_server,
        ServerKind::Angular => settings.angular_language_server,
        ServerKind::Svelte => settings.svelte_language_server,
        ServerKind::Python => settings.python_language_server_enabled,
        ServerKind::Ruff => settings.ruff_enabled,
        _ => true,
    }
}

pub(crate) fn setting_key(kind: ServerKind) -> &'static str {
    match kind {
        ServerKind::Vue => "frameworks.vue.languageServer",
        ServerKind::Angular => "frameworks.angular.languageServer",
        ServerKind::Svelte => "frameworks.svelte.languageServer",
        _ => unreachable!("only framework servers have Auto/Disabled settings"),
    }
}

pub(crate) fn needs_trust(kind: ServerKind, reason: &str) -> bool {
    if kind == ServerKind::Rust {
        return reason == "rust-analyzer requires a trusted folder";
    }
    framework::name(kind).is_some() && reason.ends_with("requires a trusted folder")
}

impl Foundation {
    pub(crate) fn framework_settings_changed(
        &mut self,
        changed: [bool; 3],
        cx: &mut Context<Self>,
    ) {
        for (kind, changed) in KINDS.into_iter().zip(changed) {
            if changed {
                self.retire_web_language_server(kind, cx);
            }
        }
        if changed.into_iter().any(|changed| changed) {
            if changed[0] && self.lsp_session.is_some() {
                if self.web_lsp.vue_bridge.plugin_loaded {
                    self.lsp_tsdk_restart_pending = true;
                    self.restart_for_pending_tsdk(cx);
                } else if self.settings.vue_language_server {
                    self.restart_typescript_for_vue_plugin(cx);
                }
            }
            self.sync_language_server(cx);
        }
    }

    fn restart_typescript_for_vue_plugin(&self, cx: &mut Context<Self>) {
        let Some(root) = self.project_root.clone() else {
            return;
        };
        if self.server_trust() != Some(true) || self.web_lsp.seeded_features {
            return;
        }
        let path = self.lsp_environment.path.clone();
        let epoch = self.lsp_epoch;
        let job = cx.background_executor().spawn(async move {
            match web::discover(ServerKind::Vue, &root, true, &path) {
                Discovery::Found(found) => {
                    framework::vue_typescript_plugin(&root, &found.command).is_some()
                }
                Discovery::NotFound(_) => false,
            }
        });
        cx.spawn(async move |this, cx| {
            if job.await {
                let _ = this.update(cx, |this, cx| {
                    if this.lsp_epoch == epoch
                        && this.settings.vue_language_server
                        && this.server_trust() == Some(true)
                    {
                        this.lsp_tsdk_restart_pending = true;
                        this.restart_for_pending_tsdk(cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn framework_server_detail(&self, kind: ServerKind) -> String {
        if let Some(state) = self.web_server_state(kind) {
            return server_detail(Some(state)).into();
        }
        if self.web_lsp.seeded_features {
            return web::install_hint(kind).unwrap_or_default().into();
        }
        if !setting(&self.settings, kind) {
            return "Disabled".into();
        }
        match self.server_trust() {
            Some(false) => format!(
                "{} language server requires a trusted folder",
                server_name(kind)
            ),
            None => "Waiting for folder trust".into(),
            Some(true) => "Starts when a matching file opens".into(),
        }
    }
}

#[cfg(test)]
#[path = "framework_lsp_tests.rs"]
pub(crate) mod framework_lsp_tests;
