use super::{line_input::LineInput, settings::Settings};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use tempest_text::{Buffer, SelectionSet};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckCommand {
    Check,
    Clippy,
}

impl CheckCommand {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Clippy => "clippy",
        }
    }
}

pub(crate) fn analyzer(settings: &Settings) -> tempest_lsp::rust::Settings {
    tempest_lsp::rust::Settings {
        path: (!settings.rust_analyzer_path.is_empty())
            .then(|| (&settings.rust_analyzer_path).into()),
        args: shlex::split(&settings.rust_analyzer_arguments)
            .unwrap_or_default()
            .into_iter()
            .map(Into::into)
            .collect(),
        check_command: settings.rust_check_command.name().into(),
        features: cargo_features(settings),
        linked_projects: Vec::new(),
    }
}

pub(crate) fn cargo_features(settings: &Settings) -> Vec<String> {
    settings
        .rust_cargo_features
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|feature| !feature.is_empty())
        .map(str::to_owned)
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Field {
    Path,
    Arguments,
    Command,
    Features,
}

impl Field {
    pub(crate) const ALL: [Self; 4] = [Self::Path, Self::Arguments, Self::Command, Self::Features];
    const TEXT: [Self; 3] = [Self::Path, Self::Arguments, Self::Features];

    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Path => "rust.analyzer.path",
            Self::Arguments => "rust.analyzer.arguments",
            Self::Command => "rust.checkOnSave.command",
            Self::Features => "rust.cargo.features",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Path => "Server path",
            Self::Arguments => "Server arguments",
            Self::Command => "Check-on-save command",
            Self::Features => "Cargo features",
        }
    }

    fn text_index(self) -> Option<usize> {
        Self::TEXT.iter().position(|&field| field == self)
    }
}

pub(crate) struct Draft {
    saved: [String; 3],
    inputs: [LineInput; 3],
    saved_command: CheckCommand,
    pub(crate) command: CheckCommand,
    pub(crate) focus: Option<Field>,
    pub(crate) scroll: Cell<f32>,
    pub(crate) error: Option<String>,
}

impl Draft {
    pub(crate) fn new(settings: &Settings) -> Self {
        let saved = [
            settings.rust_analyzer_path.clone(),
            settings.rust_analyzer_arguments.clone(),
            settings.rust_cargo_features.clone(),
        ];
        let inputs = saved.each_ref().map(|text| LineInput {
            buffer: Buffer::new(text),
            selections: SelectionSet::caret(text.len()),
            ..LineInput::default()
        });
        Self {
            saved,
            inputs,
            saved_command: settings.rust_check_command,
            command: settings.rust_check_command,
            focus: None,
            scroll: Cell::default(),
            error: None,
        }
    }

    pub(crate) fn input(&self, field: Field) -> Option<&LineInput> {
        Some(&self.inputs[field.text_index()?])
    }

    pub(crate) fn input_mut(&mut self) -> Option<&mut LineInput> {
        Some(&mut self.inputs[self.focus?.text_index()?])
    }

    pub(crate) fn changes(&self) -> Vec<(Field, String)> {
        let mut changes: Vec<_> = Field::TEXT
            .into_iter()
            .zip(&self.inputs)
            .zip(&self.saved)
            .filter_map(|((field, input), saved)| {
                let value = input.buffer.serialize();
                (&value != saved).then_some((field, value))
            })
            .collect();
        if self.command != self.saved_command {
            changes.push((Field::Command, self.command.name().into()));
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::settings::{default_file, load};
    use serde_json::json;
    use std::path::Path;

    #[test]
    fn rust_settings_default_file_and_invalid_options() {
        let defaults = Settings::default();
        assert_eq!(load(&defaults, Some(&default_file())).unwrap(), defaults);
        let settings = analyzer(&defaults);
        assert_eq!(settings.path, None);
        assert!(settings.args.is_empty());
        assert_eq!(settings.check_command, "check");
        assert!(settings.features.is_empty());

        for (key, value) in [
            ("rust.analyzer.arguments", "--log-file 'unfinished"),
            ("rust.checkOnSave.command", "build"),
        ] {
            let error = load(&defaults, Some(&json!({key: value}).to_string())).unwrap_err();
            assert!(error.message.contains(key));
        }
    }

    #[test]
    fn rust_settings_convert_arguments_and_features() {
        for (features, expected) in [
            ("a b", json!(["a", "b"])),
            ("a,b", json!(["a", "b"])),
            ("all", json!("all")),
            ("all,b", json!(["all", "b"])),
            ("", json!([])),
        ] {
            let source = json!({
                "rust.analyzer.path": "/bin/custom-analyzer",
                "rust.analyzer.arguments": "--log-file 'server log'",
                "rust.checkOnSave.command": "clippy",
                "rust.cargo.features": features,
            });
            let settings =
                analyzer(&load(&Settings::default(), Some(&source.to_string())).unwrap());
            assert_eq!(
                settings.path.as_deref(),
                Some(Path::new("/bin/custom-analyzer"))
            );
            assert_eq!(settings.args, ["--log-file", "server log"]);
            assert_eq!(settings.check_command, "clippy");
            assert_eq!(
                tempest_lsp::rust::configuration(&settings, true)["cargo"]["features"],
                expected
            );
        }
    }
}
