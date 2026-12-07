//! Typed settings for choosing and launching an agent.

use std::{cell::Cell, ffi::OsString};

use serde::{Deserialize, Serialize};
use tempest_agent::{
    event::PermissionMode,
    preset::{AgentId, PRESETS, Preset},
};
use tempest_text::{Buffer, SelectionSet};

use crate::state::{line_input::LineInput, settings::Settings};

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
impl AgentChoice {
    pub(crate) const ALL: [Self; 4] = [Self::Claude, Self::Gemini, Self::Codex, Self::Custom];

    pub(crate) const fn setting_value(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Codex => "codex",
            Self::Custom => "custom",
        }
    }
}

impl Mode {
    pub(crate) const fn setting_value(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::FullAccess => "fullAccess",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Field {
    ClaudePath,
    GeminiPath,
    CodexPath,
    CustomCommand,
    CustomArguments,
}

impl Field {
    pub(crate) const ALL: [Self; 5] = [
        Self::ClaudePath,
        Self::GeminiPath,
        Self::CodexPath,
        Self::CustomCommand,
        Self::CustomArguments,
    ];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::ClaudePath => "agents.claude.path",
            Self::GeminiPath => "agents.gemini.path",
            Self::CodexPath => "agents.codex.path",
            Self::CustomCommand => "agents.custom.command",
            Self::CustomArguments => "agents.custom.arguments",
        }
    }

    fn value(self, settings: &Settings) -> &str {
        match self {
            Self::ClaudePath => &settings.agents_claude_path,
            Self::GeminiPath => &settings.agents_gemini_path,
            Self::CodexPath => &settings.agents_codex_path,
            Self::CustomCommand => &settings.agents_custom_command,
            Self::CustomArguments => &settings.agents_custom_arguments,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Control {
    DefaultAgent,
    Text(Field),
    Permission(usize),
}

impl Control {
    pub(crate) const ORDER: [Self; 10] = [
        Self::DefaultAgent,
        Self::Text(Field::ClaudePath),
        Self::Permission(0),
        Self::Text(Field::GeminiPath),
        Self::Permission(1),
        Self::Text(Field::CodexPath),
        Self::Permission(2),
        Self::Text(Field::CustomCommand),
        Self::Text(Field::CustomArguments),
        Self::Permission(3),
    ];
}

const MODE_KEYS: [&str; 4] = [
    "agents.claude.permissionMode",
    "agents.gemini.permissionMode",
    "agents.codex.permissionMode",
    "agents.custom.permissionMode",
];

fn modes(settings: &Settings) -> [Mode; 4] {
    [
        settings.agents_claude_mode,
        settings.agents_gemini_mode,
        settings.agents_codex_mode,
        settings.agents_custom_mode,
    ]
}

pub(crate) struct Draft {
    fields: [LineInput; 5],
    original_fields: [String; 5],
    original_default: AgentChoice,
    original_modes: [Mode; 4],
    pub(crate) default: AgentChoice,
    pub(crate) modes: [Mode; 4],
    pub(crate) focus: Option<Control>,
    pub(crate) scroll: Cell<f32>,
    pub(crate) error: Option<String>,
}

impl Draft {
    pub(crate) fn new(settings: &Settings) -> Self {
        Self {
            fields: Field::ALL.map(|field| {
                let text = field.value(settings);
                LineInput {
                    buffer: Buffer::new(text),
                    selections: SelectionSet::caret(text.len()),
                    ..LineInput::default()
                }
            }),
            original_fields: Field::ALL.map(|field| field.value(settings).to_owned()),
            original_default: settings.agents_default,
            original_modes: modes(settings),
            default: settings.agents_default,
            modes: modes(settings),
            focus: None,
            scroll: Cell::default(),
            error: None,
        }
    }

    pub(crate) fn input(&self, field: Field) -> &LineInput {
        &self.fields[field as usize]
    }

    pub(crate) fn focused_input(&self) -> Option<&LineInput> {
        match self.focus? {
            Control::Text(field) => Some(self.input(field)),
            _ => None,
        }
    }

    pub(crate) fn focused_input_mut(&mut self) -> Option<&mut LineInput> {
        match self.focus? {
            Control::Text(field) => Some(&mut self.fields[field as usize]),
            _ => None,
        }
    }

    pub(crate) fn changes(&self) -> Vec<(&'static str, String)> {
        let mut changes = Vec::new();
        if self.default != self.original_default {
            changes.push(("agents.default", self.default.setting_value().into()));
        }
        for (key, (mode, before)) in MODE_KEYS
            .into_iter()
            .zip(self.modes.into_iter().zip(self.original_modes))
        {
            if mode != before {
                changes.push((key, mode.setting_value().into()));
            }
        }
        for field in Field::ALL {
            let text = self.input(field).text();
            if text != self.original_fields[field as usize] {
                changes.push((field.key(), text));
            }
        }
        changes
    }
}
