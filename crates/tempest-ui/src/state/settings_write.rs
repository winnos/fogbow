//! Targeted edits to an already valid user settings file.
use super::settings::{Settings, load};
use std::ops::Range;
use tempest_project::jsonc::{self, ConfigError, Ranged};

const FILE: &str = "settings.json";
const KEY: &str = "typescript.tsdk";

pub(crate) fn edit_tsdk(source: &str, tsdk: &str) -> Result<(String, Settings), ConfigError> {
    let before = load(&Settings::default(), Some(source))?;
    let ast = jsonc::parse(FILE, source)?;
    let object = ast.as_object().expect("validated settings object");
    let properties = &object.properties;
    let mut edited = source.to_owned();
    let matches = |index: usize| properties[index].name.as_str() == KEY;
    if tsdk.is_empty() {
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
    } else if before.typescript_tsdk != tsdk {
        let value = serde_json::to_string(tsdk).expect("JSON string");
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
            let property = format!("{newline}  \"{KEY}\": {value}{comma}");
            edited.insert_str(object.start() + 1, &property);
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
