#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentChatScene {
    Empty,
    NotInstalled,
    Untrusted,
    Conversation,
    Busy,
    Sessions,
    PermissionEdit,
    PermissionCommand,
    DiffTab,
    Mention,
    Settings,
}

impl AgentChatScene {
    pub fn requires_folder_trust(self) -> bool {
        self != Self::Untrusted
    }
}
