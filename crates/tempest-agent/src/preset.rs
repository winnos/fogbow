//! Built-in agent commands and their installation instructions.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentId {
    Claude,
    Gemini,
    Codex,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    ClaudeStreamJson,
    Acp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstallHint {
    pub command: &'static str,
    pub note: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub id: AgentId,
    pub name: &'static str,
    pub protocol: Protocol,
    pub program: Option<&'static str>,
    pub install_hint: Option<InstallHint>,
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        id: AgentId::Claude,
        name: "Claude Code",
        protocol: Protocol::ClaudeStreamJson,
        program: Some("claude"),
        install_hint: Some(InstallHint {
            command: "curl -fsSL https://claude.ai/install.sh | bash",
            note: None,
        }),
    },
    Preset {
        id: AgentId::Gemini,
        name: "Gemini CLI",
        protocol: Protocol::Acp,
        program: Some("gemini"),
        install_hint: Some(InstallHint {
            command: "npm install -g @google/gemini-cli",
            note: None,
        }),
    },
    Preset {
        id: AgentId::Codex,
        name: "Codex",
        protocol: Protocol::Acp,
        program: Some("codex-acp"),
        install_hint: Some(InstallHint {
            command: "npm install -g @agentclientprotocol/codex-acp",
            note: Some("Sign in to Codex with its own CLI (`codex login`)"),
        }),
    },
    Preset {
        id: AgentId::Custom,
        name: "Custom ACP agent",
        protocol: Protocol::Acp,
        program: None,
        install_hint: None,
    },
];
