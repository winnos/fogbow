use std::path::Path;

use gpui::{Context, Window};

use crate::{
    foundation::Foundation,
    state::{agent_chat_scenes::AgentChatScene, dock::ToolWindowId, settings},
};

impl Foundation {
    pub fn prepare_agent_chat_scene_driver(&mut self, bin: &Path, cx: &mut Context<Self>) {
        self.prepare_web_scene_driver();
        self.run_environment = Some(bin.as_os_str().to_owned());
        let fixture_settings = serde_json::json!({
            "agents.claude.path": bin.join("claude"),
        });
        self.apply_settings(
            settings::load(&self.settings, Some(&fixture_settings.to_string())),
            cx,
        );
    }

    pub fn advance_agent_chat_scene(
        &mut self,
        kind: AgentChatScene,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.trust_dialog_visible() {
            self.answer_folder_trust(kind.requires_folder_trust(), cx);
            return false;
        }
        if self.server_trust() != Some(kind.requires_folder_trust()) || !self.tree_scene_ready(cx) {
            return false;
        }
        if !self.dock.showing(ToolWindowId::AgentChat) {
            self.show_tool_window(ToolWindowId::AgentChat, window, cx);
        }
        let ready = match kind {
            AgentChatScene::Empty if self.agent_launch_config().is_some() => {
                if !self.agent_chat_composer_focused() {
                    self.focus_agent_chat_composer(window, cx);
                }
                true
            }
            AgentChatScene::NotInstalled => self.agent_install_command().is_some(),
            AgentChatScene::Untrusted => self.agent_discovery_scope().is_none(),
            _ => false,
        };
        if ready {
            self.hold_scene_caret(cx);
        }
        ready
    }
}
