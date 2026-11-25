//! Documentation markup, preserving plain text and server-marked code.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MarkupKind {
    Markdown,
    PlainText,
    Code(String),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Markup {
    pub kind: MarkupKind,
    pub text: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    pub contents: Vec<Markup>,
    pub range: Option<Range>,
}

pub(crate) fn markup(value: Value) -> Result<Markup, Error> {
    if let Value::String(text) = value {
        return Ok(Markup {
            kind: MarkupKind::Markdown,
            text,
        });
    }
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Content { kind: String, value: String },
        Code { language: String, value: String },
    }
    let (kind, text) =
        match serde_json::from_value::<Wire>(value).map_err(|e| Error::Protocol(e.to_string()))? {
            Wire::Content { kind, value } => (
                match kind.as_str() {
                    "markdown" => MarkupKind::Markdown,
                    "plaintext" => MarkupKind::PlainText,
                    _ => return Err(Error::Protocol("unknown markup kind".into())),
                },
                value,
            ),
            Wire::Code { language, value } => (MarkupKind::Code(language), value),
        };
    Ok(Markup { kind, text })
}
pub(crate) fn documentation(value: Option<Value>) -> Result<Option<Markup>, Error> {
    value
        .filter(|value| !value.is_null())
        .map(|value| match value {
            Value::String(text) => Ok(Markup {
                kind: MarkupKind::PlainText,
                text,
            }),
            value => markup(value),
        })
        .transpose()
}
fn normalize(value: Value) -> Result<Option<Hover>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    #[derive(Deserialize)]
    struct Wire {
        contents: Value,
        range: Option<Range>,
    }
    let wire: Wire = serde_json::from_value(value).map_err(|e| Error::Protocol(e.to_string()))?;
    let contents = match wire.contents {
        Value::Array(values) => values
            .into_iter()
            .map(markup)
            .collect::<Result<Vec<_>, _>>()?,
        Value::Null => Vec::new(),
        value => vec![markup(value)?],
    }
    .into_iter()
    .filter(|markup| !markup.text.is_empty())
    .collect::<Vec<_>>();
    Ok((!contents.is_empty()).then_some(Hover {
        contents,
        range: wire.range,
    }))
}
pub async fn request(
    connection: Connection,
    uri: String,
    position: Position,
) -> Result<Option<Hover>, Error> {
    if !connection.capabilities.hover {
        return Err(Error::Unsupported);
    }
    normalize(
        connection
            .router
            .request(
                "textDocument/hover",
                json!({"textDocument":{"uri":uri},"position":position}),
            )
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{answer, params, position, range, run},
    };
    #[test]
    fn bare_documentation_strings_are_plain_and_hover_strings_remain_markdown() {
        let text = "*literal* `code`";
        assert_eq!(
            documentation(Some(json!(text))).unwrap().unwrap().kind,
            MarkupKind::PlainText
        );
        assert_eq!(
            normalize(json!({"contents":text}))
                .unwrap()
                .unwrap()
                .contents[0]
                .kind,
            MarkupKind::Markdown
        );
    }
    #[test]
    fn hover_accepts_markup_content_marked_string_and_marked_string_array() {
        run(async {
            let markdown = Markup {
                kind: MarkupKind::Markdown,
                text: "**doc**".into(),
            };
            let plain = Markup {
                kind: MarkupKind::PlainText,
                text: "plain".into(),
            };
            let code = Markup {
                kind: MarkupKind::Code("ts".into()),
                text: "const x = 1".into(),
            };
            for (contents, expected) in [
                (
                    json!({"kind":"markdown","value":"**doc**"}),
                    vec![markdown.clone()],
                ),
                (json!({"kind":"plaintext","value":"plain"}), vec![plain]),
                (json!("**doc**"), vec![markdown.clone()]),
                (
                    json!({"language":"ts","value":"const x = 1"}),
                    vec![code.clone()],
                ),
                (
                    json!(["**doc**", {"language":"ts","value":"const x = 1"}]),
                    vec![markdown, code],
                ),
            ] {
                let actual = answer(
                    Encoding::Utf16,
                    json!({"contents":contents,"range":range(2)}),
                    "textDocument/hover",
                    params(),
                    |connection| request(connection, "file:///source.ts".into(), position()),
                )
                .await
                .unwrap()
                .unwrap();
                assert_eq!(actual.contents, expected);
                assert_eq!(
                    actual.range,
                    Some(serde_json::from_value(range(2)).unwrap())
                );
            }
        });
    }
    #[test]
    fn hover_null_and_empty_contents_are_none() {
        run(async {
            for response in [
                Value::Null,
                json!({"contents":[]}),
                json!({"contents":""}),
                json!({"contents":null}),
                json!({"contents":{"kind":"markdown","value":""}}),
            ] {
                assert_eq!(
                    answer(
                        Encoding::Utf16,
                        response,
                        "textDocument/hover",
                        params(),
                        |connection| request(connection, "file:///source.ts".into(), position())
                    )
                    .await
                    .unwrap(),
                    None
                );
            }
        });
    }
}
