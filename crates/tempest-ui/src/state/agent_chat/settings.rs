//! Typed settings for choosing and launching an agent.

use std::ffi::OsString;

use serde::{Deserialize, Serialize};
use tempest_agent::{
    event::PermissionMode,
    preset::{AgentId, PRESETS, Preset},
};

use crate::state::settings::Settings;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentChoice {
    Claude,
    Gemini,
    Codex,
    Custom,
}

impl AgentChoice {
    pub(crate) fn preset(self) -> &'static Preset {
        let id = match self {
            Self::Claude => AgentId::Claude,
            Self::Gemini => AgentId::Gemini,
            Self::Codex => AgentId::Codex,
            Self::Custom => AgentId::Custom,
        };
        PRESETS
            .iter()
            .find(|preset| preset.id == id)
            .expect("built-in agent")
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    Ask,
    FullAccess,
}

impl From<Mode> for PermissionMode {
    fn from(mode: Mode) -> Self {
        match mode {
            Mode::Ask => Self::Ask,
            Mode::FullAccess => Self::FullAccess,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LaunchSettings {
    pub preset: &'static Preset,
    pub command: String,
    pub mode: PermissionMode,
    arguments: String,
}

impl LaunchSettings {
    pub(crate) fn selected(settings: &Settings) -> Self {
        Self::for_agent(settings, settings.agents_default.preset().id)
    }

    pub(crate) fn for_agent(settings: &Settings, agent: AgentId) -> Self {
        let (command, mode) = match agent {
            AgentId::Claude => (&settings.agents_claude_path, settings.agents_claude_mode),
            AgentId::Gemini => (&settings.agents_gemini_path, settings.agents_gemini_mode),
            AgentId::Codex => (&settings.agents_codex_path, settings.agents_codex_mode),
            AgentId::Custom => (&settings.agents_custom_command, settings.agents_custom_mode),
        };
        let arguments = if agent == AgentId::Custom {
            settings.agents_custom_arguments.clone()
        } else {
            String::new()
        };
        Self {
            preset: PRESETS.iter().find(|preset| preset.id == agent).unwrap(),
            command: command.clone(),
            mode: mode.into(),
            arguments,
        }
    }

    pub(crate) fn arguments(&self) -> Vec<OsString> {
        shlex::split(&self.arguments)
            .unwrap_or_default()
            .into_iter()
            .map(Into::into)
            .collect()
    }
}
