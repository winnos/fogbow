//! Effective per-file formatting preferences and their sources.
use super::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use tempest_project::editorconfig::{EditorConfig, IndentSize, Source, Sources};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Quotes {
    Auto,
    Single,
    Double,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Semicolons {
    Auto,
    Insert,
    Remove,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrailingCommas {
    Auto,
    None,
    Multiline,
    All,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportPathStyle {
    Shortest,
    Relative,
    NonRelative,
    ProjectRelative,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    EditorConfig { file: PathBuf, line: Option<u32> },
    Prettier { file: Option<PathBuf> },
    PrettierDefault,
    PrettierRule,
    Eslint { file: Option<PathBuf> },
    Settings,
    Default,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sourced<T> {
    pub value: T,
    pub origin: Origin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formatter {
    Prettier,
    TypeScript,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeStyle {
    pub indent_size: Sourced<u32>,
    pub insert_spaces: Sourced<bool>,
    pub quotes: Sourced<Quotes>,
    pub semicolons: Sourced<Semicolons>,
    pub trailing_commas: Sourced<TrailingCommas>,
    pub space_inside_braces: Sourced<bool>,
    pub space_inside_brackets: Sourced<bool>,
    pub type_only_imports: Sourced<bool>,
    pub import_path: Sourced<ImportPathStyle>,
    pub formatter: Formatter,
    pub unread: Option<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrettierValues {
    pub tab_width: Option<u32>,
    pub invalid_tab_width: bool,
    pub use_tabs: Option<bool>,
    pub single_quote: Option<bool>,
    pub semi: Option<bool>,
    pub trailing_comma: Option<TrailingCommas>,
    pub bracket_spacing: Option<bool>,
}

impl PrettierValues {
    pub fn from_config(config: &Value) -> Self {
        let tab_width = config["tabWidth"]
            .as_u64()
            .and_then(|width| u32::try_from(width).ok())
            .filter(|width| *width > 0);
        Self {
            tab_width,
            invalid_tab_width: config["tabWidth"].is_number() && tab_width.is_none(),
            use_tabs: config["useTabs"].as_bool(),
            single_quote: config["singleQuote"].as_bool(),
            semi: config["semi"].as_bool(),
            trailing_comma: match config["trailingComma"].as_str() {
                Some("none") => Some(TrailingCommas::None),
                Some("es5") => Some(TrailingCommas::Multiline),
                Some("all") => Some(TrailingCommas::All),
                _ => None,
            },
            bracket_spacing: config["bracketSpacing"].as_bool(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrettierInput {
    pub with_editorconfig: PrettierValues,
    pub without_editorconfig: PrettierValues,
    pub file: Option<PathBuf>,
}

impl PrettierInput {
    fn sourced<T: Copy>(
        &self,
        key: impl Fn(&PrettierValues) -> Option<T>,
        editorconfig: Option<&Source>,
        default: T,
    ) -> Sourced<T> {
        if let Some(value) = key(&self.without_editorconfig) {
            return Sourced {
                value,
                origin: Origin::Prettier {
                    file: self.file.clone(),
                },
            };
        }
        if let Some(value) = key(&self.with_editorconfig) {
            return from_editorconfig(value, editorconfig);
        }
        Sourced {
            value: default,
            origin: Origin::PrettierDefault,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EslintIndent {
    Spaces(u32),
    Tabs,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EslintInput {
    pub quotes: Option<Quotes>,
    pub semi: Option<Semicolons>,
    pub comma_dangle: Option<TrailingCommas>,
    pub indent: Option<EslintIndent>,
    pub object_curly_spacing: Option<bool>,
    pub array_bracket_spacing: Option<bool>,
    pub type_imports: Option<bool>,
    pub file: Option<PathBuf>,
}

impl EslintInput {
    pub fn from_rules(rules: &Value, file: Option<PathBuf>) -> Self {
        Self {
            quotes: rule_value(rules, "quotes", Quotes::Double, |value| {
                match value.as_str()? {
                    "single" => Some(Quotes::Single),
                    "double" => Some(Quotes::Double),
                    _ => None,
                }
            }),
            semi: rule_value(rules, "semi", Semicolons::Insert, |value| {
                always_or_never(value).map(semicolon_choice)
            }),
            comma_dangle: rule_value(rules, "comma-dangle", TrailingCommas::None, |value| {
                match value.as_str()? {
                    "never" => Some(TrailingCommas::None),
                    "always-multiline" | "only-multiline" => Some(TrailingCommas::Multiline),
                    "always" => Some(TrailingCommas::All),
                    _ => None,
                }
            }),
            indent: rule_value(rules, "indent", EslintIndent::Spaces(4), |value| {
                if value.as_str() == Some("tab") {
                    Some(EslintIndent::Tabs)
                } else {
                    indent_columns(value).map(EslintIndent::Spaces)
                }
            }),
            object_curly_spacing: rule_value(rules, "object-curly-spacing", false, always_or_never),
            array_bracket_spacing: rule_value(
                rules,
                "array-bracket-spacing",
                false,
                always_or_never,
            ),
            type_imports: active_rule(&rules["@typescript-eslint/consistent-type-imports"]).map(
                |rule| {
                    rule.get(1).and_then(|options| options["prefer"].as_str())
                        != Some("no-type-imports")
                },
            ),
            file,
        }
    }

    fn sourced<T>(&self, value: T) -> Sourced<T> {
        Sourced {
            value,
            origin: Origin::Eslint {
                file: self.file.clone(),
            },
        }
    }

    fn or_settings<T: PartialEq>(&self, value: Option<T>, setting: T, default: T) -> Sourced<T> {
        value.map_or_else(
            || from_settings(setting, default),
            |value| self.sourced(value),
        )
    }
}

fn indent_columns(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?)
        .ok()
        .filter(|value| (1..=16).contains(value))
}

#[test]
fn severity_only_eslint_rules_use_their_defaults() {
    let rules = serde_json::json!({
        "semi": [2],
        "quotes": [1],
        "indent": [2],
        "comma-dangle": [2],
        "object-curly-spacing": [2],
        "array-bracket-spacing": [2]
    });
    assert_eq!(
        EslintInput::from_rules(&rules, None),
        EslintInput {
            quotes: Some(Quotes::Double),
            semi: Some(Semicolons::Insert),
            comma_dangle: Some(TrailingCommas::None),
            indent: Some(EslintIndent::Spaces(4)),
            object_curly_spacing: Some(false),
            array_bracket_spacing: Some(false),
            ..Default::default()
        },
    );
}

#[test]
fn eslint_caps_indent_sizes_and_prettier_accepts_positive_widths() {
    for (size, prettier_width, eslint_width) in [
        (-1, None, None),
        (0, None, None),
        (1, Some(1), Some(1)),
        (16, Some(16), Some(16)),
        (17, Some(17), None),
    ] {
        let prettier = PrettierValues::from_config(&serde_json::json!({"tabWidth": size}));
        let eslint = EslintInput::from_rules(&serde_json::json!({"indent": [2, size]}), None);
        assert_eq!(
            (prettier.tab_width, eslint.indent),
            (prettier_width, eslint_width.map(EslintIndent::Spaces)),
            "tool indent size {size}",
        );
    }
}

fn active_rule(rule: &Value) -> Option<&[Value]> {
    let rule = rule.as_array()?;
    let severity = rule.first()?;
    (matches!(severity.as_u64(), Some(1 | 2))
        || matches!(severity.as_str(), Some("warn" | "error")))
    .then_some(rule)
}

fn rule_value<T: Copy>(
    rules: &Value,
    name: &str,
    default: T,
    parse: impl Fn(&Value) -> Option<T>,
) -> Option<T> {
    [&rules[format!("@stylistic/{name}")], &rules[name]]
        .into_iter()
        .find_map(|rule| match active_rule(rule)?.get(1) {
            Some(value) => parse(value),
            None => Some(default),
        })
}

fn always_or_never(value: &Value) -> Option<bool> {
    match value.as_str()? {
        "always" => Some(true),
        "never" => Some(false),
        _ => None,
    }
}

fn semicolon_choice(insert: bool) -> Semicolons {
    if insert {
        Semicolons::Insert
    } else {
        Semicolons::Remove
    }
}

fn from_settings<T: PartialEq>(value: T, default: T) -> Sourced<T> {
    let origin = if value == default {
        Origin::Default
    } else {
        Origin::Settings
    };
    Sourced { value, origin }
}

fn from_editorconfig<T>(value: T, source: Option<&Source>) -> Sourced<T> {
    let (file, line) = source.map_or_else(
        // Prettier can return EditorConfig values without a file in the project.
        || (PathBuf::new(), None),
        |source| (source.file.clone(), source.line),
    );
    Sourced {
        value,
        origin: Origin::EditorConfig { file, line },
    }
}

#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    pub settings: &'a Settings,
    pub editorconfig: Option<&'a (EditorConfig, Sources)>,
    pub tab_width: u32,
    pub prettier: Option<&'a PrettierInput>,
    pub eslint: Option<&'a EslintInput>,
    pub trusted: bool,
}

pub fn resolve(inputs: &Inputs<'_>) -> CodeStyle {
    let settings = inputs.settings;
    let defaults = Settings::default();
    let empty = (EditorConfig::default(), Sources::default());
    let (editorconfig, sources) = inputs.editorconfig.unwrap_or(&empty);
    let empty_eslint = EslintInput::default();
    let eslint = inputs
        .eslint
        .filter(|_| inputs.trusted)
        .unwrap_or(&empty_eslint);
    let mut style = CodeStyle {
        indent_size: match editorconfig.indent_size {
            Some(size) => from_editorconfig(
                match size {
                    IndentSize::Columns(columns) => columns,
                    IndentSize::TabWidth => inputs.tab_width,
                },
                sources.indent_size.as_ref(),
            ),
            None => match eslint.indent {
                Some(EslintIndent::Spaces(columns)) => eslint.sourced(columns),
                _ => from_settings(settings.tab_size, defaults.tab_size),
            },
        },
        insert_spaces: match editorconfig.insert_spaces {
            Some(spaces) => from_editorconfig(spaces, sources.indent_style.as_ref()),
            None => match eslint.indent {
                Some(indent) => eslint.sourced(matches!(indent, EslintIndent::Spaces(_))),
                None => from_settings(settings.insert_spaces, defaults.insert_spaces),
            },
        },
        quotes: eslint.or_settings(
            eslint.quotes,
            settings.code_style_quotes,
            defaults.code_style_quotes,
        ),
        semicolons: eslint.or_settings(
            eslint.semi,
            settings.code_style_semicolons,
            defaults.code_style_semicolons,
        ),
        trailing_commas: eslint.or_settings(
            eslint.comma_dangle,
            settings.code_style_trailing_commas,
            defaults.code_style_trailing_commas,
        ),
        space_inside_braces: eslint.or_settings(
            eslint.object_curly_spacing,
            settings.code_style_space_inside_braces,
            defaults.code_style_space_inside_braces,
        ),
        space_inside_brackets: eslint.or_settings(
            eslint.array_bracket_spacing,
            settings.code_style_space_inside_brackets,
            defaults.code_style_space_inside_brackets,
        ),
        type_only_imports: eslint.or_settings(
            eslint.type_imports,
            settings.code_style_type_only_imports,
            defaults.code_style_type_only_imports,
        ),
        import_path: from_settings(
            settings.code_style_import_path,
            defaults.code_style_import_path,
        ),
        formatter: Formatter::TypeScript,
        unread: (!inputs.trusted).then_some("folder not trusted"),
    };
    if let Some(prettier) = inputs.prettier.filter(|_| inputs.trusted) {
        let (editorconfig_width, width_source) =
            match (editorconfig.insert_spaces, editorconfig.indent_size) {
                (Some(true), Some(IndentSize::Columns(width))) => {
                    (Some(width), sources.indent_size.as_ref())
                }
                _ => (editorconfig.tab_width, sources.tab_width.as_ref()),
            };
        style.formatter = Formatter::Prettier;
        style.indent_size = prettier.sourced(|values| values.tab_width, width_source, 2);
        // The merged options can hide a valid EditorConfig width behind an invalid override.
        if prettier.without_editorconfig.invalid_tab_width
            && style.indent_size.origin == Origin::PrettierDefault
            && let Some(width) = editorconfig_width
        {
            style.indent_size = from_editorconfig(width, width_source);
        }
        style.insert_spaces = prettier.sourced(
            |values| values.use_tabs.map(|tabs| !tabs),
            sources
                .indent_style
                .as_ref()
                .or(sources.indent_size.as_ref()),
            true,
        );
        style.quotes = prettier.sourced(
            |values| {
                values.single_quote.map(|single| {
                    if single {
                        Quotes::Single
                    } else {
                        Quotes::Double
                    }
                })
            },
            None,
            Quotes::Double,
        );
        style.semicolons = prettier.sourced(
            |values| values.semi.map(semicolon_choice),
            None,
            Semicolons::Insert,
        );
        style.trailing_commas =
            prettier.sourced(|values| values.trailing_comma, None, TrailingCommas::All);
        style.space_inside_braces = prettier.sourced(|values| values.bracket_spacing, None, true);
        style.space_inside_brackets = Sourced {
            value: false,
            origin: Origin::PrettierRule,
        };
    }
    if !style.insert_spaces.value {
        style.indent_size = if editorconfig.tab_width.is_some() {
            from_editorconfig(inputs.tab_width, sources.tab_width.as_ref())
        } else {
            from_settings(inputs.tab_width, defaults.tab_size)
        };
    }
    style
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: &'static str,
    pub value: String,
    pub source: String,
    pub note: Option<&'static str>,
}

pub fn rows(style: &CodeStyle, root: Option<&Path>) -> Vec<Row> {
    let row = |label, value: String, origin: &Origin| Row {
        label,
        value,
        source: origin_text(origin, root),
        note: None,
    };
    let yes_no = |value| if value { "Yes".into() } else { "No".into() };
    let mut trailing_commas = row(
        "Trailing commas",
        match style.trailing_commas.value {
            TrailingCommas::Auto => "Auto",
            TrailingCommas::None => "None",
            TrailingCommas::Multiline => "Multiline",
            TrailingCommas::All => "All",
        }
        .into(),
        &style.trailing_commas.origin,
    );
    trailing_commas.note = (style.formatter == Formatter::TypeScript)
        .then_some("Not applied by the TypeScript formatter");
    vec![
        row(
            "Indent size",
            style.indent_size.value.to_string(),
            &style.indent_size.origin,
        ),
        row(
            "Indent style",
            if style.insert_spaces.value {
                "Spaces"
            } else {
                "Tabs"
            }
            .into(),
            &style.insert_spaces.origin,
        ),
        row(
            "Quotes",
            match style.quotes.value {
                Quotes::Auto => "Auto",
                Quotes::Single => "Single",
                Quotes::Double => "Double",
            }
            .into(),
            &style.quotes.origin,
        ),
        row(
            "Semicolons",
            match style.semicolons.value {
                Semicolons::Auto => "Auto",
                Semicolons::Insert => "Insert",
                Semicolons::Remove => "Remove",
            }
            .into(),
            &style.semicolons.origin,
        ),
        trailing_commas,
        row(
            "Spaces inside braces",
            yes_no(style.space_inside_braces.value),
            &style.space_inside_braces.origin,
        ),
        row(
            "Spaces inside brackets",
            yes_no(style.space_inside_brackets.value),
            &style.space_inside_brackets.origin,
        ),
        row(
            "Import quote",
            "Same as quote style".into(),
            &style.quotes.origin,
        ),
        row(
            "Type-only imports",
            yes_no(style.type_only_imports.value),
            &style.type_only_imports.origin,
        ),
        row(
            "Import path style",
            match style.import_path.value {
                ImportPathStyle::Shortest => "Shortest",
                ImportPathStyle::Relative => "Relative",
                ImportPathStyle::NonRelative => "Non-relative",
                ImportPathStyle::ProjectRelative => "Project-relative",
            }
            .into(),
            &style.import_path.origin,
        ),
    ]
}

fn origin_text(origin: &Origin, root: Option<&Path>) -> String {
    let relative = |file: &Path, fallback: &str| {
        root.and_then(|root| file.strip_prefix(root).ok())
            .or_else(|| (!file.is_absolute()).then_some(file))
            .filter(|path| !path.as_os_str().is_empty())
            .or_else(|| file.file_name().map(Path::new))
            .map_or_else(
                || fallback.to_owned(),
                |path| path.to_string_lossy().into_owned(),
            )
    };
    match origin {
        Origin::EditorConfig { file, line } => {
            let file = relative(file, ".editorconfig");
            match line {
                Some(line) => format!("{file}:{line}"),
                None => file,
            }
        }
        Origin::Prettier { file } => file
            .as_deref()
            .map_or_else(|| "Prettier".to_owned(), |file| relative(file, "Prettier")),
        Origin::PrettierDefault => "Prettier default".to_owned(),
        Origin::PrettierRule => "Prettier".to_owned(),
        Origin::Eslint { file } => file
            .as_deref()
            .map_or_else(|| "ESLint".to_owned(), |file| relative(file, "ESLint")),
        Origin::Settings => "Tempest settings".to_owned(),
        Origin::Default => "default".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempest_project::editorconfig::{IndentSize, Source};

    fn inputs(settings: &Settings) -> Inputs<'_> {
        Inputs {
            settings,
            editorconfig: None,
            tab_width: settings.tab_size,
            prettier: None,
            eslint: None,
            trusted: true,
        }
    }

    fn editorconfig() -> (EditorConfig, Sources) {
        let source = Source {
            file: "/project/src/.editorconfig".into(),
            line: Some(3),
        };
        (
            EditorConfig {
                insert_spaces: Some(true),
                indent_size: Some(IndentSize::Columns(6)),
                ..EditorConfig::default()
            },
            Sources {
                indent_style: Some(source.clone()),
                indent_size: Some(source),
                ..Sources::default()
            },
        )
    }

    #[test]
    fn prettier_owns_its_keys_when_it_formats() {
        let settings = Settings::default();
        let editorconfig = editorconfig();
        let prettier = PrettierInput {
            with_editorconfig: PrettierValues {
                tab_width: Some(2),
                use_tabs: Some(false),
                ..PrettierValues::default()
            },
            without_editorconfig: PrettierValues {
                tab_width: Some(2),
                ..PrettierValues::default()
            },
            file: Some("/project/.prettierrc".into()),
        };
        let eslint = EslintInput::from_rules(&json!({"quotes": [2, "single"]}), None);
        let style = resolve(&Inputs {
            editorconfig: Some(&editorconfig),
            prettier: Some(&prettier),
            eslint: Some(&eslint),
            ..inputs(&settings)
        });
        assert_eq!(style.formatter, Formatter::Prettier);
        assert_eq!(
            style.indent_size,
            Sourced {
                value: 2,
                origin: Origin::Prettier {
                    file: prettier.file.clone()
                }
            }
        );
        assert_eq!(
            style.insert_spaces,
            Sourced {
                value: true,
                origin: Origin::EditorConfig {
                    file: "/project/src/.editorconfig".into(),
                    line: Some(3)
                }
            }
        );
        assert_eq!(
            style.quotes,
            Sourced {
                value: Quotes::Double,
                origin: Origin::PrettierDefault
            }
        );
        assert_eq!(style.semicolons.value, Semicolons::Insert);
        assert_eq!(style.trailing_commas.value, TrailingCommas::All);
        assert!(style.space_inside_braces.value);

        let mut editorconfig = editorconfig;
        editorconfig.0.insert_spaces = None;
        editorconfig.0.tab_width = Some(5);
        editorconfig.1.tab_width = Some(Source {
            file: "/project/.editorconfig".into(),
            line: Some(7),
        });
        let prettier = PrettierInput {
            with_editorconfig: PrettierValues {
                tab_width: Some(5),
                ..PrettierValues::default()
            },
            ..PrettierInput::default()
        };
        let style = resolve(&Inputs {
            editorconfig: Some(&editorconfig),
            prettier: Some(&prettier),
            ..inputs(&settings)
        });
        assert_eq!(
            style.indent_size,
            Sourced {
                value: 5,
                origin: Origin::EditorConfig {
                    file: "/project/.editorconfig".into(),
                    line: Some(7),
                },
            }
        );
    }

    #[test]
    fn eslint_rejects_zero_and_prettier_preserves_wide_configured_indent() {
        let settings = Settings {
            tab_size: 7,
            ..Settings::default()
        };
        let eslint = EslintInput::from_rules(&json!({"indent": [2, 0]}), None);
        let style = resolve(&Inputs {
            eslint: Some(&eslint),
            ..inputs(&settings)
        });
        assert_eq!(style.indent_size.value, 7);
        assert_eq!(style.indent_size.origin, Origin::Settings);

        // Both Prettier results contain the explicit override, masking EditorConfig.
        let values = PrettierValues::from_config(&json!({"tabWidth": 17}));
        let prettier = PrettierInput {
            with_editorconfig: values.clone(),
            without_editorconfig: values,
            file: Some("/project/.prettierrc".into()),
        };
        let config_file = "/project/.editorconfig".into();
        let editorconfig = (
            EditorConfig {
                insert_spaces: Some(true),
                indent_size: Some(IndentSize::Columns(5)),
                ..Default::default()
            },
            Sources {
                indent_size: Some(Source {
                    file: config_file,
                    line: Some(3),
                }),
                ..Default::default()
            },
        );
        let style = resolve(&Inputs {
            editorconfig: Some(&editorconfig),
            prettier: Some(&prettier),
            ..inputs(&settings)
        });
        assert_eq!(style.indent_size.value, 17);
        assert_eq!(
            style.indent_size.origin,
            Origin::Prettier {
                file: Some("/project/.prettierrc".into()),
            }
        );
    }

    #[test]
    fn brackets_are_never_padded_under_prettier() {
        let settings = Settings {
            code_style_space_inside_brackets: true,
            ..Settings::default()
        };
        let prettier = PrettierInput::default();
        let eslint =
            EslintInput::from_rules(&json!({"array-bracket-spacing": [2, "always"]}), None);
        let style = resolve(&Inputs {
            prettier: Some(&prettier),
            eslint: Some(&eslint),
            ..inputs(&settings)
        });
        assert_eq!(
            style.space_inside_brackets,
            Sourced {
                value: false,
                origin: Origin::PrettierRule
            }
        );
        assert_eq!(
            style.indent_size,
            Sourced {
                value: 2,
                origin: Origin::PrettierDefault
            }
        );
    }

    #[test]
    fn without_prettier_editorconfig_then_eslint_then_settings_then_default() {
        let settings = Settings {
            tab_size: 7,
            code_style_quotes: Quotes::Double,
            code_style_semicolons: Semicolons::Remove,
            ..Settings::default()
        };
        let editorconfig = editorconfig();
        let eslint =
            EslintInput::from_rules(&json!({"indent": [2, 4], "quotes": [2, "single"]}), None);
        let base = inputs(&settings);
        let eslint_input = Inputs {
            eslint: Some(&eslint),
            ..base
        };
        let style = resolve(&Inputs {
            editorconfig: Some(&editorconfig),
            ..eslint_input
        });
        assert_eq!(style.formatter, Formatter::TypeScript);
        assert_eq!(style.indent_size.value, 6);
        assert!(matches!(
            style.indent_size.origin,
            Origin::EditorConfig { .. }
        ));
        assert_eq!(
            style.quotes,
            Sourced {
                value: Quotes::Single,
                origin: Origin::Eslint { file: None }
            }
        );
        assert_eq!(
            style.semicolons,
            Sourced {
                value: Semicolons::Remove,
                origin: Origin::Settings
            }
        );
        assert_eq!(
            style.trailing_commas,
            Sourced {
                value: TrailingCommas::Auto,
                origin: Origin::Default
            }
        );
        assert_eq!(
            resolve(&eslint_input).indent_size,
            Sourced {
                value: 4,
                origin: Origin::Eslint { file: None }
            }
        );
        assert_eq!(
            resolve(&base).indent_size,
            Sourced {
                value: 7,
                origin: Origin::Settings
            }
        );
    }

    #[test]
    fn keys_prettier_does_not_own_come_from_eslint_then_settings() {
        let settings = Settings {
            code_style_type_only_imports: true,
            code_style_import_path: ImportPathStyle::Relative,
            ..Settings::default()
        };
        let prettier = PrettierInput::default();
        let eslint = EslintInput::from_rules(
            &json!({"@typescript-eslint/consistent-type-imports": [2, {"prefer": "no-type-imports"}]}),
            Some("/project/eslint.config.js".into()),
        );
        let base = Inputs {
            prettier: Some(&prettier),
            ..inputs(&settings)
        };
        let style = resolve(&Inputs {
            eslint: Some(&eslint),
            ..base
        });
        assert_eq!(
            style.type_only_imports,
            Sourced {
                value: false,
                origin: Origin::Eslint {
                    file: eslint.file.clone()
                }
            }
        );
        assert_eq!(
            style.import_path,
            Sourced {
                value: ImportPathStyle::Relative,
                origin: Origin::Settings
            }
        );
        assert_eq!(
            resolve(&base).type_only_imports,
            Sourced {
                value: true,
                origin: Origin::Settings
            }
        );
    }

    #[test]
    fn an_untrusted_folder_reads_no_tool_config() {
        let settings = Settings::default();
        let editorconfig = editorconfig();
        let prettier = PrettierInput::default();
        let eslint = EslintInput::from_rules(&json!({"quotes": [2, "single"]}), None);
        let style = resolve(&Inputs {
            editorconfig: Some(&editorconfig),
            prettier: Some(&prettier),
            eslint: Some(&eslint),
            trusted: false,
            ..inputs(&settings)
        });
        assert_eq!(style.formatter, Formatter::TypeScript);
        assert_eq!(style.unread, Some("folder not trusted"));
        assert_eq!(style.indent_size.value, 6);
        assert_eq!(
            style.quotes,
            Sourced {
                value: Quotes::Auto,
                origin: Origin::Default
            }
        );
    }

    #[test]
    fn tabs_mode_uses_the_tab_width_as_indent_size() {
        let settings = Settings {
            tab_size: 8,
            ..Settings::default()
        };
        let prettier = PrettierInput {
            without_editorconfig: PrettierValues {
                use_tabs: Some(true),
                tab_width: Some(2),
                ..PrettierValues::default()
            },
            ..PrettierInput::default()
        };
        let eslint = EslintInput::from_rules(&json!({"indent": [2, "tab"]}), None);
        let base = inputs(&settings);
        for input in [
            Inputs {
                prettier: Some(&prettier),
                ..base
            },
            Inputs {
                eslint: Some(&eslint),
                ..base
            },
        ] {
            let style = resolve(&input);
            assert!(!style.insert_spaces.value);
            assert_eq!(
                style.indent_size,
                Sourced {
                    value: 8,
                    origin: Origin::Settings
                }
            );
        }
    }

    #[test]
    fn stylistic_rules_win_over_core_rules_and_off_rules_do_not_count() {
        let eslint = EslintInput::from_rules(
            &json!({
                "@stylistic/quotes": [1, "double"],
                "quotes": [2, "single"],
                "@stylistic/semi": ["off", "always"],
                "semi": ["warn", "never"],
                "@stylistic/comma-dangle": [0, "always"],
                "comma-dangle": [0, "never"],
                "@typescript-eslint/consistent-type-imports": [0, {"prefer": "type-imports"}]
            }),
            None,
        );
        assert_eq!(eslint.quotes, Some(Quotes::Double));
        assert_eq!(eslint.semi, Some(Semicolons::Remove));
        assert_eq!(eslint.comma_dangle, None);
        assert_eq!(eslint.type_imports, None);
    }

    #[test]
    fn each_eslint_and_prettier_value_maps_to_the_documented_style() {
        for (rule, style) in [("single", Quotes::Single), ("double", Quotes::Double)] {
            assert_eq!(
                EslintInput::from_rules(&json!({"quotes": [2, rule]}), None).quotes,
                Some(style)
            );
        }
        for (rule, style) in [
            ("always", Semicolons::Insert),
            ("never", Semicolons::Remove),
        ] {
            assert_eq!(
                EslintInput::from_rules(&json!({"semi": [2, rule]}), None).semi,
                Some(style)
            );
        }
        for (rule, style) in [
            ("never", TrailingCommas::None),
            ("always-multiline", TrailingCommas::Multiline),
            ("only-multiline", TrailingCommas::Multiline),
            ("always", TrailingCommas::All),
        ] {
            assert_eq!(
                EslintInput::from_rules(&json!({"comma-dangle": [2, rule]}), None).comma_dangle,
                Some(style)
            );
        }
        for (rule, expected) in [("always", true), ("never", false)] {
            let eslint = EslintInput::from_rules(
                &json!({"object-curly-spacing": [2, rule], "array-bracket-spacing": [2, rule], "indent": [2, 3]}),
                None,
            );
            assert_eq!(eslint.object_curly_spacing, Some(expected));
            assert_eq!(eslint.array_bracket_spacing, Some(expected));
            assert_eq!(eslint.indent, Some(EslintIndent::Spaces(3)));
        }
        let eslint = EslintInput::from_rules(
            &json!({"quotes": [2, "backtick"], "comma-dangle": [2, {"arrays": "never"}], "indent": [2, "tab"],
                "@typescript-eslint/consistent-type-imports": [2, {"prefer": "type-imports"}]}),
            None,
        );
        assert_eq!(eslint.quotes, None);
        assert_eq!(eslint.comma_dangle, None);
        assert_eq!(eslint.indent, Some(EslintIndent::Tabs));
        assert_eq!(eslint.type_imports, Some(true));
        assert_eq!(
            EslintInput::from_rules(
                &json!({"@typescript-eslint/consistent-type-imports": [2]}),
                None
            )
            .type_imports,
            Some(true)
        );

        let settings = Settings::default();
        for (tool, commas) in [
            ("none", TrailingCommas::None),
            ("es5", TrailingCommas::Multiline),
            ("all", TrailingCommas::All),
        ] {
            for (choice, quotes, semi) in [
                (true, Quotes::Single, Semicolons::Insert),
                (false, Quotes::Double, Semicolons::Remove),
            ] {
                let configured = PrettierValues::from_config(&json!({
                    "tabWidth": 3, "useTabs": false, "singleQuote": choice, "semi": choice,
                    "trailingComma": tool, "bracketSpacing": choice,
                }));
                let prettier = PrettierInput {
                    without_editorconfig: configured,
                    ..PrettierInput::default()
                };
                let style = resolve(&Inputs {
                    prettier: Some(&prettier),
                    ..inputs(&settings)
                });
                assert_eq!(style.indent_size.value, 3);
                assert_eq!(
                    style.insert_spaces,
                    Sourced {
                        value: true,
                        origin: Origin::Prettier { file: None }
                    }
                );
                assert_eq!(style.quotes.value, quotes);
                assert_eq!(style.semicolons.value, semi);
                assert_eq!(style.trailing_commas.value, commas);
                assert_eq!(style.space_inside_braces.value, choice);
            }
        }
    }

    #[test]
    fn a_setting_equal_to_its_default_is_sourced_as_default() {
        let settings = super::super::settings::load(
            &Settings::default(),
            Some(r#"{"codeStyle.quotes":"auto","codeStyle.typeOnlyImports":true,"editor.insertSpaces":true}"#),
        )
        .unwrap();
        let style = resolve(&inputs(&settings));
        assert_eq!(style.quotes.origin, Origin::Default);
        assert_eq!(style.insert_spaces.origin, Origin::Default);
        assert_eq!(style.type_only_imports.origin, Origin::Settings);
    }

    #[test]
    fn rows_show_project_relative_sources() {
        let settings = Settings {
            code_style_import_path: ImportPathStyle::NonRelative,
            ..Settings::default()
        };
        let editorconfig = editorconfig();
        let prettier = PrettierInput {
            with_editorconfig: PrettierValues {
                use_tabs: Some(false),
                ..PrettierValues::default()
            },
            without_editorconfig: PrettierValues {
                single_quote: Some(true),
                ..PrettierValues::default()
            },
            file: Some("/project/packages/app/.prettierrc".into()),
        };
        let eslint = EslintInput::from_rules(
            &json!({"@typescript-eslint/consistent-type-imports": [2]}),
            Some("/project/eslint.config.js".into()),
        );
        let style = resolve(&Inputs {
            prettier: Some(&prettier),
            eslint: Some(&eslint),
            editorconfig: Some(&editorconfig),
            ..inputs(&settings)
        });
        let rows = rows(&style, Some(Path::new("/project")));
        for (label, value, source) in [
            ("Indent size", "2", "Prettier default"),
            ("Indent style", "Spaces", "src/.editorconfig:3"),
            ("Quotes", "Single", "packages/app/.prettierrc"),
            ("Spaces inside brackets", "No", "Prettier"),
            ("Type-only imports", "Yes", "eslint.config.js"),
            ("Import path style", "Non-relative", "Tempest settings"),
        ] {
            let row = rows.iter().find(|row| row.label == label).unwrap();
            assert_eq!(row.value, value);
            assert_eq!(row.source, source);
        }
    }

    #[test]
    fn rows_cover_every_key_once() {
        let settings = Settings::default();
        let style = resolve(&inputs(&settings));
        assert_eq!(
            rows(&style, None)
                .iter()
                .map(|row| row.label)
                .collect::<Vec<_>>(),
            [
                "Indent size",
                "Indent style",
                "Quotes",
                "Semicolons",
                "Trailing commas",
                "Spaces inside braces",
                "Spaces inside brackets",
                "Import quote",
                "Type-only imports",
                "Import path style",
            ]
        );
    }
}

impl CodeStyle {
    pub fn server_style(&self, tab_width: u32) -> tempest_lsp::configuration::Style {
        let insert_spaces = self.insert_spaces.value;
        tempest_lsp::configuration::Style {
            indent_size: if insert_spaces {
                self.indent_size.value
            } else {
                tab_width
            },
            tab_size: tab_width,
            insert_spaces,
            semicolons: self.semicolons.value.into(),
            quote: self.quotes.value.into(),
            space_inside_braces: self.space_inside_braces.value,
            space_inside_brackets: self.space_inside_brackets.value,
            type_only_imports: self.type_only_imports.value,
            import_path: self.import_path.value.into(),
        }
    }
}

impl From<Semicolons> for tempest_lsp::configuration::Semicolons {
    fn from(value: Semicolons) -> Self {
        match value {
            Semicolons::Auto => Self::Ignore,
            Semicolons::Insert => Self::Insert,
            Semicolons::Remove => Self::Remove,
        }
    }
}

impl From<Quotes> for tempest_lsp::configuration::Quote {
    fn from(value: Quotes) -> Self {
        match value {
            Quotes::Auto => Self::Auto,
            Quotes::Single => Self::Single,
            Quotes::Double => Self::Double,
        }
    }
}

impl From<ImportPathStyle> for tempest_lsp::configuration::ImportPath {
    fn from(value: ImportPathStyle) -> Self {
        match value {
            ImportPathStyle::Shortest => Self::Shortest,
            ImportPathStyle::Relative => Self::Relative,
            ImportPathStyle::NonRelative => Self::NonRelative,
            ImportPathStyle::ProjectRelative => Self::ProjectRelative,
        }
    }
}
