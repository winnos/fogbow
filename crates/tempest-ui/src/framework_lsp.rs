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
            if changed[0]
                && self.lsp_session.is_some()
                && (self.web_lsp.vue_bridge.plugin_loaded
                    || (self.settings.vue_language_server
                        && self.vue_plugin_configured() == Some(true)))
            {
                self.lsp_tsdk_restart_pending = true;
                self.restart_for_pending_tsdk(cx);
            }
            self.sync_language_server(cx);
        }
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

    pub(crate) fn discovered_vue_server(&self) -> Option<std::path::PathBuf> {
        let root = self.project_root.as_ref()?;
        if self.server_trust() != Some(true) || self.web_lsp.seeded_features {
            return None;
        }
        match web::discover(ServerKind::Vue, root, true, &self.lsp_environment.path) {
            Discovery::Found(found) => Some(found.command),
            Discovery::NotFound(_) => None,
        }
    }

    fn vue_plugin_configured(&self) -> Option<bool> {
        let command = self.discovered_vue_server()?;
        let root = self.project_root.as_ref()?;
        Some(framework::vue_typescript_plugin(root, &command).is_some())
    }

    pub(crate) fn vue_plugin_missing(&self) -> bool {
        self.vue_plugin_configured() == Some(false)
    }

    pub(crate) fn vue_plugin_status_detail(&self) -> Option<String> {
        let command = self.discovered_vue_server()?;
        let (server, plugin) =
            framework::vue_plugin_version_mismatch(self.project_root.as_ref()?, &command)?;
        Some(format!(
            "Vue language server {server} and @vue/typescript-plugin {plugin} have different versions"
        ))
    }
}

#[cfg(test)]
#[path = "framework_lsp_tests.rs"]
pub(crate) mod framework_lsp_tests;
