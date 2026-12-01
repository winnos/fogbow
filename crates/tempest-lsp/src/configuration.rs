//! Workspace settings shared by TypeScript and JavaScript.

use crate::{
    formatting::{self, FormattingOptions},
    inlay_hints,
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Semicolons {
    Ignore,
    Insert,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Quote {
    Auto,
    Single,
    Double,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImportPath {
    Shortest,
    Relative,
    NonRelative,
    ProjectRelative,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Style {
    pub indent_size: u32,
    pub tab_size: u32,
    pub insert_spaces: bool,
    pub semicolons: Semicolons,
    pub quote: Quote,
    pub space_inside_braces: bool,
    pub space_inside_brackets: bool,
    pub type_only_imports: bool,
    pub import_path: ImportPath,
}

pub fn settings(inlay: &inlay_hints::Preferences, style: Option<&Style>) -> Value {
    let mut payload = inlay_hints::configuration(inlay);
    let Some(style) = style else { return payload };
    let format = json!({
        "indentSize": style.indent_size,
        "tabSize": style.tab_size,
        "convertTabsToSpaces": style.insert_spaces,
        "semicolons": style.semicolons,
        "insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces": style.space_inside_braces,
        "insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets": style.space_inside_brackets,
    });
    for language in ["typescript", "javascript"] {
        let section = &mut payload["settings"][language];
        section["format"] = format.clone();
        // The TypeScript language server forwards this section as user preferences.
        let hints = &mut section["inlayHints"];
        hints["quotePreference"] = json!(style.quote);
        hints["importModuleSpecifierPreference"] = json!(style.import_path);
        hints["preferTypeOnlyAutoImports"] = json!(style.type_only_imports);
    }
    payload
}

pub async fn push(
    connection: &Connection,
    inlay: &inlay_hints::Preferences,
    style: Option<&Style>,
) -> Result<(), Error> {
    connection
        .router
        .notify("workspace/didChangeConfiguration", settings(inlay, style))
        .await
}

pub async fn ensure(connection: &Connection, uri: String, style: &Style) -> Result<(), Error> {
    if !connection.capabilities.range_formatting {
        return Ok(());
    }
    let start = Position {
        line: 0,
        character: 0,
    };
    formatting::request(
        connection.clone(),
        &uri,
        Some(Range { start, end: start }),
        FormattingOptions {
            tab_size: style.tab_size as usize,
            indent_size: Some(style.indent_size as usize),
            insert_spaces: style.insert_spaces,
            ..FormattingOptions::default()
        },
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{connection, run},
    };
    use serde_json::json;
    use std::sync::Arc;

    fn style() -> Style {
        Style {
            indent_size: 2,
            tab_size: 4,
            insert_spaces: false,
            semicolons: Semicolons::Remove,
            quote: Quote::Single,
            space_inside_braces: false,
            space_inside_brackets: true,
            type_only_imports: true,
            import_path: ImportPath::NonRelative,
        }
    }

    #[test]
    fn without_a_style_the_payload_is_the_inlay_payload() {
        let prefs = inlay_hints::Preferences {
            parameter_names: true,
            ..Default::default()
        };
        assert_eq!(
            settings(&prefs, None).to_string(),
            inlay_hints::configuration(&prefs).to_string()
        );
    }

    #[test]
    fn preferences_ride_the_inlay_section_and_format_keys_ride_format() {
        let prefs = inlay_hints::Preferences {
            variable_types: true,
            ..Default::default()
        };
        let payload = settings(&prefs, Some(&style()));
        let section = &payload["settings"]["typescript"];
        assert_eq!(section["inlayHints"]["includeInlayVariableTypeHints"], true);
        assert_eq!(section["inlayHints"]["quotePreference"], "single");
        assert_eq!(
            section["inlayHints"]["importModuleSpecifierPreference"],
            "non-relative"
        );
        assert_eq!(section["inlayHints"]["preferTypeOnlyAutoImports"], true);
        assert_eq!(
            section["format"],
            json!({
                "indentSize":2, "tabSize":4, "convertTabsToSpaces":false, "semicolons":"remove",
                "insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces":false,
                "insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets":true
            })
        );
        assert_eq!(
            payload["settings"]["completions"],
            json!({"completeFunctionCalls":true})
        );
        assert!(section.get("preferences").is_none());
    }

    #[test]
    fn every_key_is_always_present() {
        let prefs = inlay_hints::Preferences::default();
        let style = Style {
            insert_spaces: true,
            semicolons: Semicolons::Ignore,
            quote: Quote::Auto,
            space_inside_braces: true,
            space_inside_brackets: false,
            type_only_imports: false,
            import_path: ImportPath::Shortest,
            ..style()
        };
        let payload = settings(&prefs, Some(&style));
        let section = &payload["settings"]["typescript"];
        let mut hints =
            inlay_hints::configuration(&prefs)["settings"]["typescript"]["inlayHints"].clone();
        hints["quotePreference"] = json!("auto");
        hints["importModuleSpecifierPreference"] = json!("shortest");
        hints["preferTypeOnlyAutoImports"] = json!(false);
        assert_eq!(section["inlayHints"], hints);
        assert_eq!(
            section["format"],
            json!({
                "indentSize":2, "tabSize":4, "convertTabsToSpaces":true, "semicolons":"ignore",
                "insertSpaceAfterOpeningAndBeforeClosingNonemptyBraces":true,
                "insertSpaceAfterOpeningAndBeforeClosingNonemptyBrackets":false
            })
        );
    }

    #[test]
    fn both_languages_get_the_same_sections() {
        let payload = settings(&inlay_hints::Preferences::default(), Some(&style()));
        assert_eq!(
            payload["settings"]["typescript"],
            payload["settings"]["javascript"]
        );
    }

    #[test]
    fn ensure_is_an_empty_range_formatting_request_and_is_skipped_without_the_capability() {
        run(async {
            let uri = "file:///project/probe.ts";
            let (mut connection, mut peer) = connection(Encoding::Utf16, false);
            ensure(&connection, uri.into(), &style()).await.unwrap();
            connection
                .router
                .notify("test/barrier", serde_json::Value::Null)
                .await
                .unwrap();
            assert_eq!(
                peer.receive().await.unwrap().unwrap()["method"],
                "test/barrier"
            );

            Arc::make_mut(&mut connection.capabilities).range_formatting = true;
            let task = tokio::spawn(async move { ensure(&connection, uri.into(), &style()).await });
            let request = peer.receive().await.unwrap().unwrap();
            assert_eq!(request["method"], "textDocument/rangeFormatting");
            assert_eq!(
                request["params"],
                json!({
                    "textDocument":{"uri":uri},
                    "range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},
                    "options":{"insertSpaces":false,"tabSize":4,"indentSize":2}
                })
            );
            peer.send(json!({
                "jsonrpc":"2.0","id":request["id"],"result":[
                    {"range":request["params"]["range"],"newText":"discard me"}
                ]
            }))
            .await
            .unwrap();
            task.await.unwrap().unwrap();
        });
    }
}
