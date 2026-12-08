//! User settings schema and atomic, toolkit-independent validation.
use fogbow_project::jsonc::{self, ConfigError, Ranged, Value};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use super::agent_chat::settings::{AgentChoice, Mode as AgentMode};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BreadcrumbsPlacement {
    Bottom,
    Top,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SettingType {
    Theme,
    String,
    Integer,
    Number,
    Boolean,
    Object,
    BreadcrumbsPlacement,
    Quotes,
    Semicolons,
    TrailingCommas,
    ImportPathStyle,
    TailwindUnknownClass,
    TodoPatterns,
    KeepAwakeMode,
    RustCheckCommand,
    AgentId,
    AgentPermissionMode,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchemaMappings(pub Vec<(String, String)>);

impl Serialize for SchemaMappings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(glob, target)| (glob, target)))
    }
}

impl SchemaMappings {
    fn parse(source: &str, value: &Value<'_>) -> Result<Self, ConfigError> {
        let error = |offset, message| ConfigError::at("settings.json", source, offset, message);
        let object = value
            .as_object()
            .ok_or_else(|| error(value.start(), "json.schemas must be an object"))?;
        let mut mappings = Vec::with_capacity(object.properties.len());
        let mut seen = HashSet::with_capacity(object.properties.len());
        let home = std::env::home_dir();
        for property in &object.properties {
            let glob = property.name.as_str();
            if glob.is_empty() {
                return Err(error(property.start(), "json.schemas has an empty glob"));
            }
            if !seen.insert(glob) {
                return Err(error(property.start(), "Repeated glob in json.schemas"));
            }
            let offset = property.value.start();
            let target = property
                .value
                .as_string_lit()
                .ok_or_else(|| error(offset, "json.schemas targets must be strings"))?;
            if target.value.is_empty() {
                return Err(error(offset, "json.schemas has an empty target"));
            }
            let target = super::json::schema_target(&target.value, home.as_deref()).ok_or_else(|| {
                error(
                    offset,
                    "json.schemas requires an absolute path (including ~/), an HTTP(S) URL, or a catalogue short name",
                )
            })?;
            mappings.push((glob.to_owned(), target));
        }
        Ok(Self(mappings))
    }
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
    (@read Object, $ty:ty, $key:expr, $source:expr, $value:expr) => {
        <$ty>::parse($source, $value)
    };
    (@read TodoPatterns, $ty:ty, $key:expr, $source:expr, $value:expr) => {
        parse_todo_patterns($source, $value)
    };
    (@read $kind:ident, $ty:ty, $key:expr, $source:expr, $value:expr) => {
        serde_json::from_str($value.text($source)).map_err(|error| {
            ConfigError::at(
                "settings.json",
                $source,
                $value.start(),
                format!("{}: {error}", $key),
            )
        })
    };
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
                    $($key => self.$field = settings_schema!(@read $kind, $ty, key, source, value)?,)*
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
    actions_on_save_reformat: bool, "actionsOnSave.reformat", Boolean, false, None, "Reformat JavaScript and TypeScript with Prettier or the TypeScript formatter when saving with ⌘S.";
    json_schemas: SchemaMappings, "json.schemas", Object, SchemaMappings::default(), None, "Map file globs to JSON Schemas in priority order.";
    breadcrumbs_enabled: bool, "editor.breadcrumbs.enabled", Boolean, true, None, "Show the current TypeScript or JavaScript symbol path beside the editor.";
    breadcrumbs_placement: BreadcrumbsPlacement, "editor.breadcrumbs.placement", BreadcrumbsPlacement, BreadcrumbsPlacement::Bottom, None, "Place the breadcrumb strip at the bottom or top of the editor.";
    inlay_enabled: bool, "editor.inlayHints.enabled", Boolean, true, None, "Show inline hints from the language server in files that support them.";
    inlay_parameter_names: bool, "editor.inlayHints.parameterNames", Boolean, true, None, "Show parameter names beside literal arguments.";
    inlay_variable_types: bool, "editor.inlayHints.variableTypes", Boolean, false, None, "Show inferred variable types.";
    inlay_return_types: bool, "editor.inlayHints.returnTypes", Boolean, true, None, "Show inferred function return types.";
    inlay_enum_values: bool, "editor.inlayHints.enumValues", Boolean, true, None, "Show inferred enum member values.";
    indent_guides: bool, "editor.indentGuides", Boolean, true, None, "Show indentation guides and highlight the enclosing block.";
    soft_wrap: bool, "editor.softWrap", Boolean, false, None, "Wrap editor lines at the available width.";
    soft_wrap_files: String, "editor.softWrap.files", String, "*.md; *.markdown; *.txt; *.rst".into(), None, "Wrap matching file names by default. Separate globs with semicolons.";
    sticky_lines: bool, "editor.stickyLines.enabled", Boolean, true, None, "Pin enclosing scope headers at the top of the editor while scrolling.";
    sticky_lines_max: u32, "editor.stickyLines.max", Integer, 5, Some((1.0, 10.0)), "Maximum number of pinned scope headers (1–10).";
    local_history_max_age_days: u32, "localHistory.maxAgeDays", Integer, 7, Some((1.0, 365.0)), "Number of days to keep local history.";
    local_history_max_size_mb: u32, "localHistory.maxSizeMB", Integer, 256, Some((16.0, 4096.0)), "Local history size cap in MiB, total for all projects.";
    clipboard_history_size: u32, "clipboard.history.size", Integer, 25, Some((1.0, 2000.0)), "Number of copied texts kept for Paste from History (1–2000).";
    clipboard_history_persist: bool, "clipboard.history.persist", Boolean, false, None, "Keep the clipboard history on disk between sessions. When off it stays in memory only.";
    typescript_max_memory: u32, "typescript.tsserver.maxMemory", Integer, super::server_memory::DEFAULT_MB, Some((0.0, 65536.0)), "TypeScript server heap limit in MB. Use 0 for Auto. Restart the server to apply changes.";
    code_style_quotes: super::code_style::Quotes, "codeStyle.quotes", Quotes, super::code_style::Quotes::Auto, None, "Quote style for JavaScript and TypeScript, including imports.";
    code_style_semicolons: super::code_style::Semicolons, "codeStyle.semicolons", Semicolons, super::code_style::Semicolons::Auto, None, "Preserve, insert, or remove semicolons.";
    code_style_trailing_commas: super::code_style::TrailingCommas, "codeStyle.trailingCommas", TrailingCommas, super::code_style::TrailingCommas::Auto, None, "Trailing comma preference. The TypeScript formatter does not apply it.";
    code_style_space_inside_braces: bool, "codeStyle.spaceInsideBraces", Boolean, true, None, "Pad the inside of nonempty braces with spaces.";
    code_style_space_inside_brackets: bool, "codeStyle.spaceInsideBrackets", Boolean, false, None, "Pad the inside of nonempty brackets with spaces.";
    code_style_type_only_imports: bool, "codeStyle.typeOnlyImports", Boolean, false, None, "Prefer type-only auto-imports when a type is requested.";
    code_style_import_path: super::code_style::ImportPathStyle, "codeStyle.importPathStyle", ImportPathStyle, super::code_style::ImportPathStyle::Shortest, None, "Module path preference for auto-imports.";
    git_annotate_inline_author: bool, "git.annotate.inlineAuthor", Boolean, false, None, "Show the author, date and subject of the caret line after its end.";
    postfix_enabled: bool, "editor.postfix.enabled", Boolean, true, None, "Offer postfix templates in JavaScript and TypeScript completion.";
    postfix_disabled: String, "editor.postfix.disabled", String, String::new(), None, "Postfix template keys to disable, separated by semicolons.";
    actions_on_save_reformat_web: bool, "actionsOnSave.reformatWeb", Boolean, false, None, "When saving with ⌘S, reformat file types that Fogbow pairs with a language server and that have no reformat setting of their own, using the project’s Prettier where it applies, otherwise that server.";
    tailwind_unknown_class: super::tailwind_unknown::Lint, "tailwind.lint.unknownClass", TailwindUnknownClass, super::tailwind_unknown::Lint::Hint, None, "Show hints for unknown Tailwind classes, or turn the check off.";
    stylelint_enabled: bool, "stylelint.enabled", Boolean, true, None, "Run the project’s Stylelint automatically for CSS, SCSS and Less.";
    actions_on_save_stylelint_fix: bool, "actionsOnSave.stylelintFix", Boolean, false, None, "Apply Stylelint fixes to CSS, SCSS and Less when saving with ⌘S.";
    emmet_enabled: bool, "emmet.enabled", Boolean, true, None, "Enable Emmet expansion in HTML, JSX, TSX, CSS, SCSS and Less.";
    emmet_jsx: bool, "emmet.jsx", Boolean, true, None, "Expand Emmet abbreviations with Tab in JSX and TSX.";
    debugger_inline_values: bool, "debugger.inlineValues", Boolean, true, None, "Show variable values at the ends of lines while paused in the debugger.";
    todo_patterns: Vec<TodoPattern>, "todo.patterns", TodoPatterns, Vec::new(), None, "Additional regular expressions to match in comments alongside TODO and FIXME.";
    navigation_bar_enabled: bool, "navigationBar.enabled", Boolean, false, None, "Show the Navigation Bar above the editor area.";
    code_vision_enabled: bool, "editor.codeVision.enabled", Boolean, true, None, "Show usage and implementation counts above JavaScript and TypeScript declarations.";
    vue_language_server: bool, "frameworks.vue.languageServer", Boolean, true, None, "Start the Vue language server automatically in trusted folders.";
    angular_language_server: bool, "frameworks.angular.languageServer", Boolean, true, None, "Start the Angular language server automatically in trusted folders.";
    svelte_language_server: bool, "frameworks.svelte.languageServer", Boolean, true, None, "Start the Svelte language server automatically in trusted folders.";
    npm_check_registry: bool, "npm.checkRegistry", Boolean, false, None, "Check the npm registry for newer dependency versions.";
    status_bar_items_keep_awake: bool, "statusBar.items.keepAwake", Boolean, true, None, "Show Keep Awake in the status bar.";
    status_bar_items_terminals: bool, "statusBar.items.terminals", Boolean, true, None, "Show Terminals in the status bar.";
    status_bar_items_ports: bool, "statusBar.items.ports", Boolean, true, None, "Show Ports in the status bar.";
    status_bar_items_background_tasks: bool, "statusBar.items.backgroundTasks", Boolean, true, None, "Show Background Tasks in the status bar.";
    keep_awake_mode: super::keep_awake::Mode, "keepAwake.mode", KeepAwakeMode, super::keep_awake::Mode::Off, None, "Prevent idle system sleep while Fogbow is open or while a run, test or debug session is active.";
    python_conda_environment_path: String, "python.condaEnvironmentPath", String, String::new(), None, "Path to a conda environment for Python interpreter discovery.";
    python_language_server_enabled: bool, "python.languageServer.enabled", Boolean, true, None, "Start basedpyright in trusted Python projects.";
    ruff_enabled: bool, "ruff.enabled", Boolean, true, None, "Use Ruff for Python lint diagnostics.";
    actions_on_save_reformat_python: bool, "actionsOnSave.reformatPython", Boolean, false, None, "Reformat Python with Ruff when saving with ⌘S.";
    rust_analyzer_path: String, "rust.analyzer.path", String, String::new(), None, "Path to rust-analyzer. An empty path uses automatic discovery.";
    rust_analyzer_arguments: String, "rust.analyzer.arguments", String, String::new(), None, "Arguments to pass to rust-analyzer, with shell-style quoting.";
    rust_check_command: super::rust_settings::CheckCommand, "rust.checkOnSave.command", RustCheckCommand, super::rust_settings::CheckCommand::Check, None, "Use cargo check or cargo clippy for Rust diagnostics on save.";
    rust_cargo_features: String, "rust.cargo.features", String, String::new(), None, "Cargo feature names separated by spaces or commas. Use all to enable all features.";
    agents_default: AgentChoice, "agents.default", AgentId, AgentChoice::Claude, None, "Choose the agent for new chats.";
    agents_claude_path: String, "agents.claude.path", String, String::new(), None, "Claude Code executable path. Leave empty for automatic discovery.";
    agents_claude_mode: AgentMode, "agents.claude.permissionMode", AgentPermissionMode, AgentMode::Ask, None, "Choose ask or fullAccess. Ask mode cannot override the agent's own allow rules.";
    agents_gemini_path: String, "agents.gemini.path", String, String::new(), None, "Gemini CLI executable path. Leave empty for automatic discovery.";
    agents_gemini_mode: AgentMode, "agents.gemini.permissionMode", AgentPermissionMode, AgentMode::Ask, None, "Choose ask or fullAccess. Ask mode cannot override the agent's own allow rules.";
    agents_codex_path: String, "agents.codex.path", String, String::new(), None, "Codex ACP adapter executable path. Leave empty for automatic discovery.";
    agents_codex_mode: AgentMode, "agents.codex.permissionMode", AgentPermissionMode, AgentMode::Ask, None, "Choose ask or fullAccess. Ask mode cannot override the agent's own allow rules.";
    agents_custom_command: String, "agents.custom.command", String, String::new(), None, "Executable path or command for the custom ACP agent.";
    agents_custom_arguments: String, "agents.custom.arguments", String, String::new(), None, "Arguments for the custom ACP agent, with shell-style quoting.";
    agents_custom_mode: AgentMode, "agents.custom.permissionMode", AgentPermissionMode, AgentMode::Ask, None, "Choose ask or fullAccess. Ask mode cannot override the agent's own allow rules.";
    status_bar_items_agent_chat: bool, "statusBar.items.agentChat", Boolean, true, None, "Show Agent Chat in the status bar after a session starts.";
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
        if key == "rust.analyzer.arguments"
            && shlex::split(&settings.rust_analyzer_arguments).is_none()
        {
            return Err(ConfigError::at(
                "settings.json",
                source,
                property.value.start(),
                "rust.analyzer.arguments: Close the quote or escape in the arguments",
            ));
        }
        if key == "agents.custom.arguments"
            && shlex::split(&settings.agents_custom_arguments).is_none()
        {
            return Err(ConfigError::at(
                "settings.json",
                source,
                property.value.start(),
                "agents.custom.arguments: Close the quote or escape in the arguments",
            ));
        }
    }
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_settings_parse_each_command_and_permission_mode() {
        use crate::state::agent_chat::settings::LaunchSettings;
        use fogbow_agent::{event::PermissionMode, preset::AgentId};

        let mut settings = load(
            &Settings::default(),
            Some(
                r#"{
            "agents.default": "custom",
            "agents.claude.path": "bin/claude",
            "agents.claude.permissionMode": "fullAccess",
            "agents.gemini.path": "bin/gemini",
            "agents.gemini.permissionMode": "fullAccess",
            "agents.codex.path": "bin/codex-acp",
            "agents.codex.permissionMode": "fullAccess",
            "agents.custom.command": "bin/acp",
            "agents.custom.arguments": "--stdio 'two words'",
            "agents.custom.permissionMode": "fullAccess"
        }"#,
            ),
        )
        .unwrap();
        assert_eq!(settings.agents_default, AgentChoice::Custom);
        assert_eq!(
            LaunchSettings::selected(&settings).arguments(),
            ["--stdio", "two words"]
        );
        for (choice, id, command) in [
            (AgentChoice::Claude, AgentId::Claude, "bin/claude"),
            (AgentChoice::Gemini, AgentId::Gemini, "bin/gemini"),
            (AgentChoice::Codex, AgentId::Codex, "bin/codex-acp"),
            (AgentChoice::Custom, AgentId::Custom, "bin/acp"),
        ] {
            settings.agents_default = choice;
            let selected = LaunchSettings::selected(&settings);
            assert_eq!(selected.preset.id, id);
            assert_eq!(selected.command, command);
            assert_eq!(selected.mode, PermissionMode::FullAccess);
        }
    }

    #[test]
    fn invalid_agent_settings_report_their_own_key() {
        let settings = Settings::default();
        let mut count = 0;
        for spec in SETTINGS
            .iter()
            .filter(|spec| spec.key.starts_with("agents."))
        {
            let source = serde_json::json!({spec.key: false}).to_string();
            let error = load(&settings, Some(&source)).unwrap_err();
            assert!(error.to_string().contains(spec.key), "{error}");
            count += 1;
        }
        assert_eq!(count, 10);
        for (key, value) in [
            ("agents.default", "unknown"),
            ("agents.claude.permissionMode", "full-access"),
            ("agents.custom.arguments", "'unterminated"),
        ] {
            let source = serde_json::json!({key: value}).to_string();
            assert!(
                load(&settings, Some(&source))
                    .unwrap_err()
                    .to_string()
                    .contains(key)
            );
        }
    }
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
    fn status_bar_items_and_keep_awake_mode_load() {
        let defaults = Settings::default();
        assert!(defaults.status_bar_items_keep_awake);
        assert!(defaults.status_bar_items_terminals);
        assert!(defaults.status_bar_items_ports);
        assert!(defaults.status_bar_items_background_tasks);
        assert_eq!(
            defaults.keep_awake_mode,
            super::super::keep_awake::Mode::Off
        );

        let source = r#"{
  "statusBar.items.keepAwake": false,
  "statusBar.items.terminals": false,
  "statusBar.items.ports": false,
  "statusBar.items.backgroundTasks": false,
  "keepAwake.mode": "whileRunning",
}"#;
        let settings = load(&defaults, Some(source)).unwrap();
        assert!(!settings.status_bar_items_keep_awake);
        assert!(!settings.status_bar_items_terminals);
        assert!(!settings.status_bar_items_ports);
        assert!(!settings.status_bar_items_background_tasks);
        assert_eq!(
            settings.keep_awake_mode,
            super::super::keep_awake::Mode::WhileRunning,
        );
    }

    #[test]
    fn unknown_keep_awake_mode_reports_its_line() {
        let error = load(&previous(), Some("{\n  \"keepAwake.mode\": \"always\"\n}")).unwrap_err();
        assert_eq!(error.file, "settings.json");
        assert_eq!(error.line, 2);
        assert!(error.message.contains("keepAwake.mode"));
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
            "json.schemas",
            "editor.breadcrumbs.enabled",
            "editor.breadcrumbs.placement",
            "editor.inlayHints.enabled",
            "editor.inlayHints.parameterNames",
            "editor.inlayHints.variableTypes",
            "editor.inlayHints.returnTypes",
            "editor.inlayHints.enumValues",
            "editor.indentGuides",
            "editor.softWrap",
            "editor.softWrap.files",
            "editor.stickyLines.enabled",
            "editor.stickyLines.max",
            "localHistory.maxAgeDays",
            "localHistory.maxSizeMB",
            "clipboard.history.size",
            "clipboard.history.persist",
            "typescript.tsserver.maxMemory",
            "codeStyle.quotes",
            "codeStyle.semicolons",
            "codeStyle.trailingCommas",
            "codeStyle.spaceInsideBraces",
            "codeStyle.spaceInsideBrackets",
            "codeStyle.typeOnlyImports",
            "codeStyle.importPathStyle",
            "git.annotate.inlineAuthor",
            "editor.postfix.enabled",
            "editor.postfix.disabled",
            "actionsOnSave.reformatWeb",
            "tailwind.lint.unknownClass",
            "stylelint.enabled",
            "actionsOnSave.stylelintFix",
            "emmet.enabled",
            "emmet.jsx",
            "debugger.inlineValues",
            "todo.patterns",
            "navigationBar.enabled",
            "editor.codeVision.enabled",
            "frameworks.vue.languageServer",
            "frameworks.angular.languageServer",
            "frameworks.svelte.languageServer",
            "npm.checkRegistry",
            "statusBar.items.keepAwake",
            "statusBar.items.terminals",
            "statusBar.items.ports",
            "statusBar.items.backgroundTasks",
            "keepAwake.mode",
            "python.condaEnvironmentPath",
            "python.languageServer.enabled",
            "ruff.enabled",
            "actionsOnSave.reformatPython",
            "rust.analyzer.path",
            "rust.analyzer.arguments",
            "rust.checkOnSave.command",
            "rust.cargo.features",
            "agents.default",
            "agents.claude.path",
            "agents.claude.permissionMode",
            "agents.gemini.path",
            "agents.gemini.permissionMode",
            "agents.codex.path",
            "agents.codex.permissionMode",
            "agents.custom.command",
            "agents.custom.arguments",
            "agents.custom.permissionMode",
            "statusBar.items.agentChat",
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

    #[test]
    fn json_schemas_reads_an_object_in_source_order_with_comments_and_a_trailing_comma() {
        let source = r#"{
            "json.schemas": {
                // The first match wins.
                "z*.json": "tsconfig",
                "a*.json": "package",
            },
        }"#;
        let settings = load(&previous(), Some(source)).unwrap();
        assert_eq!(
            settings
                .json_schemas
                .0
                .iter()
                .map(|(glob, _)| glob.as_str())
                .collect::<Vec<_>>(),
            ["z*.json", "a*.json"]
        );
    }

    #[test]
    fn json_schemas_rejects_non_objects_empty_entries_and_repeated_globs() {
        for value in ["null", "[]", "5", r#""package""#] {
            let source = format!("{{\n  \"json.schemas\": {value}\n}}");
            let error = load(&previous(), Some(&source)).unwrap_err();
            assert_eq!((error.line, error.column), (2, 19), "{value}");
            assert!(error.message.contains("object"));
        }
        for (value, message) in [
            (r#""": "package""#, "empty glob"),
            (r#""*.json": """#, "empty target"),
            (r#""*.json": null"#, "string"),
            (
                r#""*.json": "relative/schema.json""#,
                "catalogue short name",
            ),
        ] {
            let source = format!("{{\n  \"json.schemas\": {{\n  {value}\n  }}\n}}");
            let error = load(&previous(), Some(&source)).unwrap_err();
            assert_eq!(error.line, 3, "{value}");
            assert!(error.message.contains(message), "{error}");
        }
        let source = "{\n  \"json.schemas\": {\n    \"*.json\": \"package\",\n    \"*\\u002ejson\": \"tsconfig\"\n  }\n}";
        let error = load(&previous(), Some(source)).unwrap_err();
        assert_eq!((error.line, error.column), (4, 5));
        assert!(error.message.contains("Repeated glob"));
    }

    #[test]
    fn json_schemas_is_an_empty_object_in_the_default_file() {
        assert_eq!(
            serde_json::to_value(Settings::default().json_schemas).unwrap(),
            serde_json::json!({})
        );
        let default = default_file();
        assert!(default.contains("// \"json.schemas\": {},"));
        assert_eq!(
            load(&previous(), Some(&default)).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn breadcrumbs_default_to_enabled_at_the_bottom() {
        let file = default_file();
        assert!(file.contains(r#"// "editor.breadcrumbs.enabled": true,"#));
        assert!(file.contains(r#"// "editor.breadcrumbs.placement": "bottom","#));
    }

    #[test]
    fn breadcrumbs_reject_an_invalid_placement() {
        let error = load(
            &Settings::default(),
            Some(r#"{"editor.breadcrumbs.placement":"middle"}"#),
        )
        .unwrap_err();
        assert!(error.message.contains("editor.breadcrumbs.placement"));
        assert!(error.message.contains("unknown variant"));
    }

    #[test]
    fn soft_wrap_settings_parse_and_default() {
        let defaults = Settings::default();
        assert!(!defaults.soft_wrap);
        assert_eq!(defaults.soft_wrap_files, "*.md; *.markdown; *.txt; *.rst");
        let settings = load(
            &defaults,
            Some(r#"{"editor.softWrap":true,"editor.softWrap.files":"*.log; *.adoc"}"#),
        )
        .unwrap();
        assert!(settings.soft_wrap);
        assert_eq!(settings.soft_wrap_files, "*.log; *.adoc");
    }

    #[test]
    fn clipboard_history_size_is_limited_to_one_through_two_thousand() {
        let previous = previous();
        assert_eq!(Settings::default().clipboard_history_size, 25);
        assert!(!Settings::default().clipboard_history_persist);
        for size in [0, 2001] {
            let source = format!(r#"{{"clipboard.history.size":{size}}}"#);
            let error = load(&previous, Some(&source)).unwrap_err();
            assert!(error.message.contains("between 1 and 2000"));
        }
        for size in [1, 2000] {
            let source = format!(r#"{{"clipboard.history.size":{size}}}"#);
            assert_eq!(
                load(&previous, Some(&source))
                    .unwrap()
                    .clipboard_history_size,
                size
            );
        }
    }

    #[test]
    fn typescript_memory_defaults_to_4096_and_accepts_limits_from_auto_to_65536() {
        let defaults = Settings::default();
        assert_eq!(defaults.typescript_max_memory, 4096);
        for limit in [0, 1, 6144, 65536] {
            let source = format!(r#"{{"typescript.tsserver.maxMemory":{limit}}}"#);
            assert_eq!(
                load(&defaults, Some(&source))
                    .unwrap()
                    .typescript_max_memory,
                limit,
            );
        }
        for invalid in ["-1", "65537", "1.5", r#""6144""#] {
            let source = format!(r#"{{"typescript.tsserver.maxMemory":{invalid}}}"#);
            let error = load(&defaults, Some(&source)).unwrap_err();
            assert!(error.message.contains("typescript.tsserver.maxMemory"));
        }
    }

    #[test]
    fn the_code_style_enums_parse_and_reject_unknown_words() {
        use super::super::code_style::{ImportPathStyle, Quotes, Semicolons, TrailingCommas};

        let defaults = Settings::default();
        let loaded = load(
            &defaults,
            Some(
                r#"{
                    "codeStyle.quotes":"single",
                    "codeStyle.semicolons":"remove",
                    "codeStyle.trailingCommas":"multiline",
                    "codeStyle.spaceInsideBraces":false,
                    "codeStyle.spaceInsideBrackets":true,
                    "codeStyle.typeOnlyImports":true,
                    "codeStyle.importPathStyle":"project-relative"
                }"#,
            ),
        )
        .unwrap();
        assert_eq!(loaded.code_style_quotes, Quotes::Single);
        assert_eq!(loaded.code_style_semicolons, Semicolons::Remove);
        assert_eq!(loaded.code_style_trailing_commas, TrailingCommas::Multiline);
        assert!(!loaded.code_style_space_inside_braces);
        assert!(loaded.code_style_space_inside_brackets);
        assert!(loaded.code_style_type_only_imports);
        assert_eq!(
            loaded.code_style_import_path,
            ImportPathStyle::ProjectRelative
        );
        for (key, valid) in [
            ("codeStyle.quotes", &["auto", "single", "double"][..]),
            ("codeStyle.semicolons", &["auto", "insert", "remove"][..]),
            (
                "codeStyle.trailingCommas",
                &["auto", "none", "multiline", "all"][..],
            ),
            (
                "codeStyle.importPathStyle",
                &["shortest", "relative", "non-relative", "project-relative"][..],
            ),
        ] {
            for word in valid {
                let source = serde_json::json!({key: word}).to_string();
                assert!(load(&defaults, Some(&source)).is_ok(), "{source}");
            }
            let source = serde_json::json!({key: "unknown"}).to_string();
            let error = load(&defaults, Some(&source)).unwrap_err();
            assert!(error.message.contains(key));
            assert!(error.message.contains("unknown variant"));
        }
    }

    #[test]
    fn debugger_inline_values_defaults_to_true() {
        assert!(Settings::default().debugger_inline_values);
        assert!(
            !load(
                &Settings::default(),
                Some(r#"{"debugger.inlineValues":false}"#)
            )
            .unwrap()
            .debugger_inline_values
        );
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoPattern {
    pub pattern: String,
    pub case_sensitive: bool,
}

pub(crate) fn compile_todo_patterns(
    patterns: &[TodoPattern],
) -> Result<fogbow_todo::Patterns, fogbow_todo::PatternError> {
    let patterns = patterns
        .iter()
        .map(|entry| {
            if entry.pattern.is_empty() {
                return Err(fogbow_todo::PatternError {
                    name: String::new(),
                    message: "Enter a regular expression".into(),
                });
            }
            Ok(fogbow_todo::Pattern {
                name: entry.pattern.clone(),
                regex: entry.pattern.clone(),
                case_sensitive: entry.case_sensitive,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    fogbow_todo::Patterns::new(&patterns)
}

fn parse_todo_patterns(source: &str, value: &Value<'_>) -> Result<Vec<TodoPattern>, ConfigError> {
    let error = |offset, message: String| {
        ConfigError::at(
            "settings.json",
            source,
            offset,
            format!("todo.patterns: {message}"),
        )
    };
    let array = value
        .as_array()
        .ok_or_else(|| error(value.start(), "Expected an array".into()))?;
    let patterns = array
        .elements
        .iter()
        .map(|entry| {
            let object = entry
                .as_object()
                .ok_or_else(|| error(entry.start(), "Expected a pattern object".into()))?;
            let mut pattern = None;
            let mut case_sensitive = None;
            for property in &object.properties {
                match property.name.as_str() {
                    "pattern" if pattern.is_none() => {
                        pattern = Some(
                            property
                                .value
                                .as_string_lit()
                                .ok_or_else(|| {
                                    error(property.value.start(), "pattern must be a string".into())
                                })?
                                .value
                                .to_string(),
                        );
                    }
                    "caseSensitive" if case_sensitive.is_none() => {
                        let Value::BooleanLit(literal) = &property.value else {
                            return Err(error(
                                property.value.start(),
                                "caseSensitive must be a boolean".into(),
                            ));
                        };
                        case_sensitive = Some(literal.value);
                    }
                    key => {
                        return Err(error(
                            property.start(),
                            format!("Unknown or repeated property: {key}"),
                        ));
                    }
                }
            }
            let (Some(pattern), Some(case_sensitive)) = (pattern, case_sensitive) else {
                return Err(error(
                    entry.start(),
                    "Expected pattern and caseSensitive".into(),
                ));
            };
            Ok(TodoPattern {
                pattern,
                case_sensitive,
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    compile_todo_patterns(&patterns).map_err(|failure| {
        let offset = patterns
            .iter()
            .position(|entry| entry.pattern == failure.name)
            .map_or(value.start(), |index| array.elements[index].start());
        error(offset, failure.to_string())
    })?;
    Ok(patterns)
}

#[cfg(test)]
#[test]
fn todo_patterns_parse_jsonc_and_serialize_in_setting_order() {
    let settings = load(
        &Settings::default(),
        Some(
            r#"{
            "todo.patterns": [
                { "pattern": "\\bNOTE\\b", /* legacy notes */ "caseSensitive": true, },
                { "pattern": "tiếng", "caseSensitive": false },
            ],
        }"#,
        ),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(&settings.todo_patterns).unwrap(),
        serde_json::json!([
            { "pattern": r"\bNOTE\b", "caseSensitive": true },
            { "pattern": "tiếng", "caseSensitive": false }
        ])
    );
    assert_eq!(
        compile_todo_patterns(&settings.todo_patterns)
            .unwrap()
            .names(),
        ["TODO", "FIXME", r"\bNOTE\b", "tiếng"]
    );
    assert!(Settings::default().todo_patterns.is_empty());
}

#[cfg(test)]
#[test]
fn todo_patterns_report_invalid_regex_and_invalid_entries() {
    let source =
        "{\n  \"todo.patterns\": [\n    {\"pattern\":\"[\",\"caseSensitive\":true}\n  ]\n}";
    let error = load(&Settings::default(), Some(source)).unwrap_err();
    assert_eq!(error.line, 3);
    assert!(error.message.contains("Invalid TODO pattern \"[\""));
    assert!(error.message.contains("unclosed character class"));

    for value in [
        "{}",
        "[false]",
        r#"[{"pattern":"NOTE"}]"#,
        r#"[{"pattern":false,"caseSensitive":true}]"#,
        r#"[{"pattern":"NOTE","caseSensitive":"false"}]"#,
        r#"[{"pattern":"NOTE","caseSensitive":false,"name":"NOTE"}]"#,
        r#"[{"pattern":"","caseSensitive":false}]"#,
    ] {
        let source = format!(r#"{{"todo.patterns":{value}}}"#);
        assert!(
            load(&Settings::default(), Some(&source)).is_err(),
            "{value}"
        );
    }
}
