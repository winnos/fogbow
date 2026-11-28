//! User settings schema and atomic, toolkit-independent validation.
use serde::{Deserialize, Serialize};
use tempest_project::jsonc::{self, ConfigError, Ranged, Value};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingType {
    Theme,
    String,
    Integer,
    Number,
    Boolean,
}

pub struct SettingSpec {
    pub key: &'static str,
    pub value_type: SettingType,
    pub default: fn() -> serde_json::Value,
    pub range: Option<(f64, f64)>,
    pub description: &'static str,
}

// A declaration owns the typed field, default, registry row and deserialization.
macro_rules! settings_schema {
    ($( $field:ident: $ty:ty, $key:literal, $kind:ident, $default:expr, $range:expr, $description:literal; )*) => {
        #[derive(Clone, Debug, PartialEq)]
        pub struct Settings { $(pub $field: $ty,)* }

        impl Default for Settings {
            fn default() -> Self { Self { $($field: $default,)* } }
        }

        pub static SETTINGS: &[SettingSpec] = &[$(SettingSpec {
            key: $key, value_type: SettingType::$kind,
            default: || serde_json::to_value::<$ty>($default).expect("fixed setting default"),
            range: $range, description: $description,
        },)*];

        impl Settings {
            fn apply(&mut self, key: &str, source: &str, value: &Value<'_>) -> Result<(), ConfigError> {
                match key {
                    $($key => self.$field = serde_json::from_str(value.text(source))
                        .map_err(|error| ConfigError::at("settings.json", source, value.start(),
                            format!("{key}: {error}")))?,)*
                    _ => unreachable!("only registered settings are applied"),
                }
                Ok(())
            }
        }
    }
}

settings_schema! {
    completion_auto: bool, "editor.completion.auto", Boolean, true, None, "Show completions automatically while typing an identifier or after a trigger character.";
    completion_delay: u32, "editor.completion.delay", Integer, 50, Some((0.0, 1000.0)), "Milliseconds of idle typing before automatic completions are requested. Trigger characters ignore it.";
    usage_highlight: bool, "editor.usageHighlight", Boolean, true, None, "Highlight the usages of the symbol under the caret.";
    parameter_hints: bool, "editor.parameterHints.enabled", Boolean, true, None, "Show signature help automatically while typing a call.";
    hover_enabled: bool, "editor.hover.enabled", Boolean, true, None, "Show documentation when the pointer rests on a symbol.";
    theme: Theme, "theme", Theme, Theme::System, None, "Follow the system appearance, or use light or dark.";
    font_family: String, "editor.fontFamily", String, super::theme::Scales::load().expect("embedded scales").font.code.family, None, "Editor font family; unavailable fonts fall back to the bundled family.";
    font_size: u32, "editor.fontSize", Integer, 13, Some((10.0, 32.0)), "Editor font size in pixels.";
    line_height: f64, "editor.lineHeight", Number, 1.54, Some((1.0, 2.0)), "Editor line height as a multiple of font size.";
    tab_size: u32, "editor.tabSize", Integer, 4, Some((1.0, 16.0)), "Number of columns in an indentation tab stop (1–16).";
    auto_indent: bool, "editor.autoIndent", Boolean, true, None, "Keep and adjust indentation on Enter and typed closing brackets.";
    auto_surround: bool, "editor.autoSurround", Boolean, true, None, "Wrap selected text with a typed bracket or quote.";
    auto_closing_brackets: bool, "editor.autoClosingBrackets", Boolean, true, None, "Automatically close typed brackets.";
    auto_closing_quotes: bool, "editor.autoClosingQuotes", Boolean, true, None, "Automatically close typed quotes using line text rules.";
    camel_humps: bool, "editor.camelHumps", Boolean, false, None, "Word movement, deletion and selection stop inside camelCase and snake_case names.";
    insert_spaces: bool, "editor.insertSpaces", Boolean, true, None, "Insert spaces instead of a tab when indenting.";
    typescript_tsdk: String, "typescript.tsdk", String, String::new(), None, "Directory containing tsserver.js; leave empty to select TypeScript automatically.";
    project_errors: bool, "problems.projectErrors", Boolean, true, None, "Check the whole project with the TypeScript compiler for the Project Errors tab.";
    eslint_enabled: bool, "eslint.enabled", Boolean, true, None, "Run the project's ESLint automatically when it is detected.";
    prettier_enabled: bool, "prettier.enabled", Boolean, true, None, "Use the project's Prettier for Reformat Code and on-save reformat when the project declares it.";
    actions_on_save_optimize_imports: bool, "actionsOnSave.optimizeImports", Boolean, false, None, "Organize imports when saving with ⌘S.";
    actions_on_save_eslint_fix: bool, "actionsOnSave.eslintFix", Boolean, false, None, "Apply ESLint fixes when saving with ⌘S.";
    actions_on_save_reformat: bool, "actionsOnSave.reformat", Boolean, false, None, "Reformat with Prettier or the TypeScript formatter when saving with ⌘S.";
}

/// A new user's file documents every registered default without overriding it.
pub fn default_file() -> String {
    let mut source =
        String::from("// User settings. Uncomment a setting to override its default.\n{\n");
    for spec in SETTINGS {
        source.push_str(&format!(
            "  // {}\n  // \"{}\": {},\n",
            spec.description,
            spec.key,
            (spec.default)()
        ));
    }
    source.push_str("}\n");
    source
}

/// Each valid file is resolved over defaults so removing a key restores its default.
/// Publish only `Ok`: the borrowed previous settings are never modified on error.
/// `None` represents a missing or deleted file; empty text is a syntax error.
pub fn load(_previous: &Settings, source: Option<&str>) -> Result<Settings, ConfigError> {
    let mut settings = Settings::default();
    let Some(source) = source else {
        return Ok(settings);
    };
    let value = jsonc::parse("settings.json", source)?;
    let object = value.as_object().ok_or_else(|| {
        ConfigError::at(
            "settings.json",
            source,
            value.start(),
            "Expected a settings object",
        )
    })?;
    for property in &object.properties {
        let key = property.name.as_str();
        let spec = SETTINGS
            .iter()
            .find(|spec| spec.key == key)
            .ok_or_else(|| {
                ConfigError::at(
                    "settings.json",
                    source,
                    property.start(),
                    format!("Unknown setting: {key}"),
                )
            })?;
        settings.apply(key, source, &property.value)?;
        if let Some((min, max)) = spec.range {
            let number = property
                .value
                .as_number_lit()
                .and_then(|n| n.value.parse::<f64>().ok());
            if !number.is_some_and(|n| n.is_finite() && (min..=max).contains(&n)) {
                return Err(ConfigError::at(
                    "settings.json",
                    source,
                    property.value.start(),
                    format!("{key} must be between {min} and {max}"),
                ));
            }
        }
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn typescript_tsdk_defaults_to_empty_and_reads_a_string() {
        let defaults = Settings::default();
        assert!(load(&defaults, None).unwrap().typescript_tsdk.is_empty());
        let settings = load(
            &defaults,
            Some(r#"{"typescript.tsdk":"node_modules/typescript/lib"}"#),
        )
        .unwrap();
        assert_eq!(settings.typescript_tsdk, "node_modules/typescript/lib");
    }

    fn previous() -> Settings {
        load(
            &Settings::default(),
            Some(r#"{"theme":"dark", "editor.fontSize":18}"#),
        )
        .unwrap()
    }

    #[test]
    fn missing_file_yields_defaults() {
        assert_eq!(load(&previous(), None).unwrap(), Settings::default());
    }

    #[test]
    fn valid_file_overrides_only_named_keys() {
        let settings = load(&previous(), Some("{\n // custom\n \"editor.fontFamily\": \"Custom Mono\",\n \"editor.tabSize\":2, \"editor.insertSpaces\":false,\n \"editor.lineHeight\":1.8,\n}")).unwrap();
        assert_eq!(
            settings,
            Settings {
                font_family: "Custom Mono".into(),
                tab_size: 2,
                insert_spaces: false,
                line_height: 1.8,
                ..Settings::default()
            }
        );
        for theme in ["system", "light", "dark"] {
            let settings = load(
                &Settings::default(),
                Some(&format!(r#"{{"theme":"{theme}"}}"#)),
            )
            .unwrap();
            assert_eq!(serde_json::to_value(settings.theme).unwrap(), theme);
        }
    }

    #[test]
    fn wrong_type_or_unknown_key_is_an_error_and_previous_is_kept() {
        let settings = previous();
        let before = settings.clone();
        for bad in [r#""13""#, "null", "true", "[]", "{}", "13.5"] {
            let source = format!("{{\n \"theme\":\"light\",\n \"editor.fontSize\":{bad}\n}}");
            let error = load(&settings, Some(&source)).unwrap_err();
            assert_eq!(error.file, "settings.json");
            assert_eq!(error.line, 3);
            assert!(error.message.contains("editor.fontSize"));
            assert_eq!(settings, before);
        }
        for source in [
            "{\n \"theme\":\"light\",\n \"unknown\":true\n}",
            "{\n \"theme\":\"light\",\n \"editor\":{}\n}",
            "{\n \"theme\":\"unknown\"\n}",
            "[]",
            "",
            "{",
        ] {
            assert!(load(&settings, Some(source)).is_err(), "{source}");
            assert_eq!(settings, before);
        }
        assert_eq!(
            load(&settings, Some("{\n\"unknown\": 1}"))
                .unwrap_err()
                .line,
            2
        );
    }

    #[test]
    fn out_of_range_font_size_is_an_error() {
        for size in [0, 9, 33, u32::MAX] {
            let source = format!("{{\n\"editor.fontSize\":{size}\n}}");
            let error = load(&previous(), Some(&source)).unwrap_err();
            assert_eq!(error.line, 2);
            assert!(error.message.contains("between 10 and 32"));
        }
        for size in [10, 32] {
            assert_eq!(
                load(
                    &previous(),
                    Some(&format!(r#"{{"editor.fontSize":{size}}}"#))
                )
                .unwrap()
                .font_size,
                size
            );
        }
    }

    #[test]
    fn bom_settings_apply_and_keep_validation_positions() {
        let source = "\u{feff}{\"theme\":\"dark\",\"editor.fontSize\":18}";
        let settings = load(&previous(), Some(source)).unwrap();
        assert_eq!(settings.theme, Theme::Dark);
        assert_eq!(settings.font_size, 18);
        let error = load(&settings, Some("\u{feff}{\"editor.fontSize\":false}")).unwrap_err();
        assert_eq!((error.line, error.column), (1, 20));
        assert!(error.message.contains("editor.fontSize"));
    }

    #[test]
    fn tab_size_is_limited_to_one_through_sixteen() {
        let previous = previous();
        let before = previous.clone();
        for size in [17, u32::MAX, 0] {
            let source = format!(r#"{{"theme":"light","editor.tabSize":{size}}}"#);
            let error = load(&previous, Some(&source)).unwrap_err();
            assert!(error.message.contains("between 1 and 16"));
            assert_eq!(previous, before);
        }
        for size in 1..=16 {
            let source = format!(r#"{{"editor.tabSize":{size}}}"#);
            assert_eq!(load(&previous, Some(&source)).unwrap().tab_size, size);
        }
    }

    #[test]
    fn every_key_has_a_default_and_a_description() {
        let expected = [
            "editor.completion.auto",
            "editor.completion.delay",
            "editor.usageHighlight",
            "editor.hover.enabled",
            "editor.parameterHints.enabled",
            "theme",
            "editor.fontFamily",
            "editor.fontSize",
            "editor.lineHeight",
            "editor.tabSize",
            "editor.insertSpaces",
            "editor.camelHumps",
            "editor.autoIndent",
            "editor.autoSurround",
            "editor.autoClosingBrackets",
            "editor.autoClosingQuotes",
            "typescript.tsdk",
            "problems.projectErrors",
            "eslint.enabled",
            "prettier.enabled",
            "actionsOnSave.optimizeImports",
            "actionsOnSave.eslintFix",
            "actionsOnSave.reformat",
        ];
        assert_eq!(
            SETTINGS.iter().map(|s| s.key).collect::<HashSet<_>>(),
            HashSet::from(expected)
        );
        assert_eq!(SETTINGS.len(), expected.len());
        for spec in SETTINGS {
            assert!(!spec.description.is_empty(), "{}", spec.key);
            let source = serde_json::json!({spec.key: (spec.default)()}).to_string();
            assert_eq!(
                load(&previous(), Some(&source)).unwrap(),
                Settings::default(),
                "{}",
                spec.key
            );
        }
        let defaults = Settings::default();
        assert_eq!(defaults.theme, Theme::System);
        assert_eq!(
            defaults.font_family,
            super::super::theme::Scales::load()
                .unwrap()
                .font
                .code
                .family
        );
        assert_eq!(defaults.font_size, 13);
        assert_eq!(defaults.line_height, 1.54);
        assert_eq!(defaults.tab_size, 4);
        assert!(defaults.insert_spaces);
    }

    #[test]
    fn all_setting_types_and_ranges_are_checked_without_partial_application() {
        for source in [
            r#"{"editor.fontFamily":4}"#,
            r#"{"editor.insertSpaces":1}"#,
            r#"{"editor.tabSize":0}"#,
            r#"{"editor.tabSize":-1}"#,
            r#"{"editor.tabSize":2.5}"#,
            r#"{"editor.tabSize":4294967296}"#,
            r#"{"editor.lineHeight":0.99}"#,
            r#"{"editor.lineHeight":2.01}"#,
            r#"{"editor.lineHeight":"1.5"}"#,
            r#"{"editor.lineHeight":1e400}"#,
            r#"{"editor.fontSize":18,"editor.fontSize":9}"#,
        ] {
            assert!(load(&previous(), Some(source)).is_err(), "{source}");
        }
        for height in [1.0, 2.0] {
            assert_eq!(
                load(
                    &previous(),
                    Some(&format!(r#"{{"editor.lineHeight":{height}}}"#))
                )
                .unwrap()
                .line_height,
                height
            );
        }
        let source = "{\n /* editor.fontSize */\n \"editor.font\\u0053ize\": false\n}";
        let error = load(&previous(), Some(source)).unwrap_err();
        assert_eq!((error.line, error.column), (3, 26));
    }
}
