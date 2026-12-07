//! Targeted edits to an already valid user settings file.
use super::settings::{Settings, load};
use std::ops::Range;
use tempest_project::jsonc::{self, ConfigError, Ranged};

const FILE: &str = "settings.json";
const KEY: &str = "typescript.tsdk";

pub(crate) fn edit_tsdk(source: &str, tsdk: &str) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = if !tsdk.is_empty() && before.typescript_tsdk == tsdk {
        source.to_owned()
    } else {
        let value = (!tsdk.is_empty()).then(|| serde_json::to_string(tsdk).expect("JSON string"));
        edit_key(source, KEY, value)?
    };
    let after = load(&before, Some(&edited))?;
    let expected = Settings {
        typescript_tsdk: tsdk.into(),
        ..before
    };
    if after != expected {
        return Err(ConfigError::at(
            FILE,
            source,
            0,
            "Could not preserve settings",
        ));
    }
    Ok((edited, after))
}

pub(crate) fn edit_number(
    source: &str,
    key: &str,
    value: Option<u32>,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, key, value.map(|value| value.to_string()))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

fn edit_key(source: &str, key: &str, value: Option<String>) -> Result<String, ConfigError> {
    let ast = jsonc::parse(FILE, source)?;
    let object = ast.as_object().expect("validated settings object");
    let properties = &object.properties;
    let mut edited = source.to_owned();
    let matches = |index: usize| properties[index].name.as_str() == key;
    if let Some(value) = value {
        if let Some(index) = (0..properties.len()).rfind(|&index| matches(index)) {
            let value_span = &properties[index].value;
            edited.replace_range(value_span.start()..value_span.end(), &value);
        } else {
            let newline = if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            let comma = if properties.is_empty() { "" } else { "," };
            let name = serde_json::to_string(key).expect("JSON property name");
            let property = format!("{newline}  {name}: {value}{comma}");
            edited.insert_str(object.start() + 1, &property);
        }
    } else {
        let mut remove = Vec::new();
        for (index, property) in properties.iter().enumerate().filter(|(i, _)| matches(*i)) {
            // Preserve comments even between the key, colon and value.
            remove.push(property.name.start()..property.name.end());
            let colon = punctuation(source, property.name.end()..property.value.start(), b':')
                .expect("validated property colon");
            remove.push(colon..colon + 1);
            remove.push(property.value.start()..property.value.end());

            let next_start = properties
                .get(index + 1)
                .map_or(object.end() - 1, Ranged::start);
            if let Some(comma) = punctuation(source, property.end()..next_start, b',') {
                remove.push(comma..comma + 1);
            } else if let Some(previous) = (0..index).rfind(|&index| !matches(index)) {
                let comma = punctuation(
                    source,
                    properties[previous].end()..properties[previous + 1].start(),
                    b',',
                )
                .expect("validated property separator");
                remove.push(comma..comma + 1);
            }
        }
        remove.sort_unstable_by_key(|span| span.start);
        for span in remove.into_iter().rev() {
            edited.replace_range(span, "");
        }
    }
    Ok(edited)
}

pub(crate) fn toggle_postfix(
    source: &str,
    template: Option<&super::postfix::Template>,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let (key, value) = match template {
        None => (
            "editor.postfix.enabled",
            (!before.postfix_enabled).to_string(),
        ),
        Some(template) => {
            let mut keys = super::postfix::disabled(&before.postfix_disabled);
            if !keys.remove(template.key) {
                keys.insert(template.key);
            }
            let mut keys: Vec<_> = keys.into_iter().collect();
            keys.sort_unstable();
            (
                "editor.postfix.disabled",
                serde_json::to_string(&keys.join(";")).expect("JSON string"),
            )
        }
    };
    let edited = edit_key(source, key, Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

fn punctuation(source: &str, span: Range<usize>, token: u8) -> Option<usize> {
    let end = span.end;
    let mut rest = &source[span];
    loop {
        rest = rest.trim_start();
        if let Some(comment) = rest.strip_prefix("//") {
            rest = &comment[comment.find(['\r', '\n'])?..];
        } else if let Some(comment) = rest.strip_prefix("/*") {
            rest = comment.split_once("*/")?.1;
        } else {
            return (rest.as_bytes().first() == Some(&token)).then(|| end - rest.len());
        }
    }
}

pub(crate) fn edit_inline_author(
    source: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(
        source,
        "git.annotate.inlineAuthor",
        Some(enabled.to_string()),
    )?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_inline_values(
    source: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, "debugger.inlineValues", Some(enabled.to_string()))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_tailwind_unknown_class(
    source: &str,
    value: super::tailwind_unknown::Lint,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let key = "tailwind.lint.unknownClass";
    let value = serde_json::to_string(&value).expect("fixed lint setting");
    let edited = edit_key(source, key, Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_todo_patterns(
    source: &str,
    current: &[super::settings::TodoPattern],
    updated: &[super::settings::TodoPattern],
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    if before.todo_patterns != current {
        return Err(ConfigError::at(
            FILE,
            source,
            0,
            "TODO patterns changed on disk. Try again after Settings reloads.",
        ));
    }
    let value = serde_json::to_string(updated).expect("JSON TODO patterns");
    let edited = edit_key(source, "todo.patterns", Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_stylelint_enabled(
    source: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, "stylelint.enabled", Some(enabled.to_string()))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_emmet(
    source: &str,
    jsx: bool,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let key = if jsx { "emmet.jsx" } else { "emmet.enabled" };
    let edited = edit_key(source, key, Some(enabled.to_string()))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn toggle_navigation_bar(source: &str) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let value = (!before.navigation_bar_enabled).to_string();
    let edited = edit_key(source, "navigationBar.enabled", Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_framework_server(
    source: &str,
    key: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, key, Some(enabled.to_string()))?;
    let settings = load(&before, Some(&edited))?;
    Ok((edited, settings))
}

pub(crate) fn edit_npm_registry(
    source: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, "npm.checkRegistry", Some(enabled.to_string()))?;
    let settings = load(&before, Some(&edited))?;
    Ok((edited, settings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_patterns_array_edit_replaces_only_the_array_value() {
        use super::super::settings::TodoPattern;

        let source = r#"{
  // Keep this explanation next to the setting.
  "todo.patterns": [
    // Explanation for NOTE.
    {"pattern":"NOTE","caseSensitive":false},
  ],
}"#;
        let current = load(&Settings::default(), Some(source))
            .unwrap()
            .todo_patterns;
        let mut updated = current.clone();
        updated.push(TodoPattern {
            pattern: "REVIEW".into(),
            case_sensitive: false,
        });
        let (edited, settings) = edit_todo_patterns(source, &current, &updated).unwrap();
        assert_eq!(settings.todo_patterns, updated);
        assert!(edited.contains("// Keep this explanation next to the setting."));
        assert!(!edited.contains("// Explanation for NOTE."), "{edited}");
    }

    #[test]
    fn todo_patterns_write_updates_only_the_setting_and_rejects_stale_rows() {
        use super::super::settings::TodoPattern;

        let source = "{\n  // keep\n  \"theme\": \"dark\",\n}";
        let note = TodoPattern {
            pattern: r"\bNOTE\b".into(),
            case_sensitive: false,
        };
        let (added, settings) =
            edit_todo_patterns(source, &[], std::slice::from_ref(&note)).unwrap();
        assert_eq!(settings.todo_patterns, [note.clone()]);
        assert_eq!(
            added,
            source.replace("{\n", "{\n  \"todo.patterns\": [{\"pattern\":\"\\\\bNOTE\\\\b\",\"caseSensitive\":false}],\n")
        );
        assert!(edit_todo_patterns(&added, &[], &[]).is_err());
        let (removed, settings) = edit_todo_patterns(&added, &[note], &[]).unwrap();
        assert!(settings.todo_patterns.is_empty());
        assert_eq!(
            removed,
            source.replace("{\n", "{\n  \"todo.patterns\": [],\n")
        );
    }

    #[test]
    fn setting_a_key_replaces_only_its_value_and_keeps_comments() {
        let source = "\u{feff}// preface\r\n{\r\n  \"typescript.tsdk\" /* key */ : /* value */ \"old/lib\", // keep\r\n  \"theme\":\"dark\",\r\n}\r\n";
        let (edited, after) = edit_tsdk(source, "new/lib").unwrap();
        assert_eq!(edited, source.replace("\"old/lib\"", "\"new/lib\""));
        assert_eq!(after.theme, super::super::settings::Theme::Dark);
    }

    #[test]
    fn a_missing_key_is_inserted_after_the_opening_brace() {
        for source in [
            "// preface {\r\n{\r\n  \"theme\": \"dark\",\r\n}",
            "{ /* still here */ }",
        ] {
            let (edited, after) = edit_tsdk(source, "sdk").unwrap();
            assert_eq!(after.typescript_tsdk, "sdk");
            assert_eq!(
                edited.replacen(
                    if source.contains("\r\n") {
                        "\r\n  \"typescript.tsdk\": \"sdk\","
                    } else {
                        "\n  \"typescript.tsdk\": \"sdk\""
                    },
                    "",
                    1
                ),
                source
            );
        }
    }

    #[test]
    fn automatic_removes_the_property_and_its_comma() {
        for (source, expected) in [
            (
                r#"{"typescript.tsdk":"a","theme":"dark"}"#,
                r#"{"theme":"dark"}"#,
            ),
            (
                r#"{"theme":"dark","typescript.tsdk":"a","editor.tabSize":2}"#,
                r#"{"theme":"dark","editor.tabSize":2}"#,
            ),
            (
                r#"{"theme":"dark"/* , */, "typescript.tsdk"/* : */:/* inside */"a" /* , */}"#,
                r#"{"theme":"dark"/* , */ /* : *//* inside */ /* , */}"#,
            ),
            (r#"{"typescript.tsdk":"a",}"#, "{}"),
            (
                r#"{"theme":"dark","typescript.tsdk":"a","typescript.tsdk":"b"}"#,
                r#"{"theme":"dark"}"#,
            ),
        ] {
            let (edited, after) = edit_tsdk(source, "").unwrap();
            assert_eq!(edited, expected);
            assert!(after.typescript_tsdk.is_empty());
        }
    }

    #[test]
    fn an_invalid_file_is_refused() {
        for broken in [r#"{"typescript.tsdk":}"#, r#"{"editor.tabSize":99}"#] {
            assert!(edit_tsdk(broken, "sdk").is_err());
        }
    }

    #[test]
    fn paths_are_json_escaped() {
        let (edited, settings) = edit_tsdk("{}", "Thư mục/\"name\"/a\\b").unwrap();
        assert_eq!(settings.typescript_tsdk, "Thư mục/\"name\"/a\\b");
        assert!(edited.contains(r#"Thư mục/\"name\"/a\\b"#));
    }

    #[test]
    fn a_number_is_written_replaced_and_removed_keeping_comments() {
        let key = "typescript.tsserver.maxMemory";
        let source = "{\r\n  \"theme\": \"dark\", // keep\r\n}";
        let (inserted, settings) = edit_number(source, key, Some(6144)).unwrap();
        assert_eq!(
            inserted,
            "{\r\n  \"typescript.tsserver.maxMemory\": 6144,\r\n  \"theme\": \"dark\", // keep\r\n}"
        );
        assert_eq!(settings.typescript_max_memory, 6144);
        let commented = inserted.replace(": 6144", "/* key */: /* value */ 6144");
        let (replaced, settings) = edit_number(&commented, key, Some(0)).unwrap();
        assert_eq!(replaced, commented.replace("6144", "0"));
        assert_eq!(settings.typescript_max_memory, 0);
        let (removed, settings) = edit_number(&replaced, key, None).unwrap();
        assert_eq!(
            removed,
            "{\r\n  /* key */ /* value */ \r\n  \"theme\": \"dark\", // keep\r\n}"
        );
        assert_eq!(settings.typescript_max_memory, 4096);
        assert_eq!(settings.theme, super::super::settings::Theme::Dark);
        assert!(edit_number(r#"{"editor.tabSize":99}"#, key, Some(6144)).is_err());
        assert!(edit_number(source, key, Some(65537)).is_err());
    }

    #[test]
    fn editing_inline_values_replaces_only_its_value() {
        let before = "{\n  // Keep this\n  \"debugger.inlineValues\": true,\n  \"git.annotate.inlineAuthor\": true\n}\n";
        let (edited, settings) = edit_inline_values(before, false).unwrap();
        assert_eq!(edited, before.replacen("true", "false", 1));
        assert!(!settings.debugger_inline_values);
        assert!(settings.git_annotate_inline_author);
    }

    #[test]
    fn editing_a_status_bar_item_preserves_comments_and_other_keys() {
        let source =
            "{\n  // Hide Ports\n  \"statusBar.items.ports\": true,\n  \"theme\": \"dark\"\n}\n";
        let (edited, settings) = edit_status_item(source, "statusBar.items.ports", false).unwrap();
        assert_eq!(edited, source.replace("true", "false"));
        assert!(!settings.status_bar_items_ports);
        assert_eq!(settings.theme, super::super::settings::Theme::Dark);
    }

    #[test]
    fn editing_keep_awake_mode_preserves_comments_and_other_keys() {
        use super::super::keep_awake::Mode;

        let source = "{\n  // Sleep policy\n  \"keepAwake.mode\": \"off\",\n  \"statusBar.items.keepAwake\": false\n}\n";
        let (edited, settings) = edit_keep_awake_mode(source, Mode::On).unwrap();
        assert_eq!(edited, source.replace("\"off\"", "\"on\""));
        assert_eq!(settings.keep_awake_mode, Mode::On);
        assert!(!settings.status_bar_items_keep_awake);
    }
}

pub(crate) fn edit_code_vision(
    source: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(
        source,
        "editor.codeVision.enabled",
        Some(enabled.to_string()),
    )?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_theme(
    source: &str,
    theme: super::settings::Theme,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let value = serde_json::to_string(&theme).expect("fixed theme setting");
    let edited = edit_key(source, "theme", Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn toggle_look(
    source: &str,
    look: super::quick_switch::Look,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(
        source,
        look.key(),
        Some((!look.enabled(&before)).to_string()),
    )?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_status_item(
    source: &str,
    key: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, key, Some(enabled.to_string()))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_keep_awake_mode(
    source: &str,
    mode: super::keep_awake::Mode,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let value = serde_json::to_string(&mode).expect("fixed keep-awake setting");
    let edited = edit_key(source, "keepAwake.mode", Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_python_conda_path(
    source: &str,
    path: &str,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let value = serde_json::to_string(path).expect("JSON string");
    let edited = edit_key(source, "python.condaEnvironmentPath", Some(value))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_python_flag(
    source: &str,
    key: &str,
    enabled: bool,
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let edited = edit_key(source, key, Some(enabled.to_string()))?;
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_rust_setting(
    source: &str,
    changes: &[(super::rust_settings::Field, String)],
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let mut edited = source.to_owned();
    for (field, value) in changes {
        let value = serde_json::to_string(value).expect("JSON string");
        edited = edit_key(&edited, field.key(), Some(value))?;
    }
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}

pub(crate) fn edit_agent_settings(
    source: &str,
    changes: &[(&str, String)],
) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let mut edited = source.to_owned();
    for (key, value) in changes {
        let value = serde_json::to_string(value).expect("JSON string");
        edited = edit_key(&edited, key, Some(value))?;
    }
    let after = load(&before, Some(&edited))?;
    Ok((edited, after))
}
