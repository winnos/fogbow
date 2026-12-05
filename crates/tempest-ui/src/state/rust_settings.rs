use super::settings::Settings;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckCommand {
    Check,
    Clippy,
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
        check_command: match settings.rust_check_command {
            CheckCommand::Check => "check",
            CheckCommand::Clippy => "clippy",
        }
        .into(),
        features: settings
            .rust_cargo_features
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|feature| !feature.is_empty())
            .map(str::to_owned)
            .collect(),
        linked_projects: Vec::new(),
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
