//! Signature help with byte-indexed parameter labels and lossless retrigger context.
use crate::{
    hover::{self, Markup},
    lifecycle::{Connection, Encoding},
    rpc::Error,
    sync::Position,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Invoked,
    Character(char),
    ContentChange,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub label: Range<usize>,
    pub documentation: Option<Markup>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub label: String,
    pub documentation: Option<Markup>,
    pub parameters: Vec<Parameter>,
    pub active_parameter: Option<usize>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Help {
    pub signatures: Vec<Signature>,
    pub active_signature: usize,
    pub active_parameter: Option<usize>,
    pub raw: Value,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Label {
    Text(String),
    Offsets([usize; 2]),
}
#[derive(Deserialize)]
struct WireParameter {
    label: Label,
    documentation: Option<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireSignature {
    label: String,
    documentation: Option<Value>,
    #[serde(default)]
    parameters: Vec<WireParameter>,
    active_parameter: Option<usize>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireHelp {
    signatures: Vec<WireSignature>,
    active_signature: Option<usize>,
    active_parameter: Option<usize>,
}
fn byte(label: &str, offset: usize, encoding: Encoding) -> usize {
    let mut units = 0;
    for (index, character) in label.char_indices() {
        let width = match encoding {
            Encoding::Utf8 => character.len_utf8(),
            Encoding::Utf16 => character.len_utf16(),
        };
        if offset < units + width {
            return index;
        }
        units += width;
    }
    label.len()
}
fn normalize(raw: Value, encoding: Encoding) -> Result<Option<Help>, Error> {
    if raw.is_null() {
        return Ok(None);
    }
    let wire: WireHelp =
        serde_json::from_value(raw.clone()).map_err(|e| Error::Protocol(e.to_string()))?;
    if wire.signatures.is_empty() {
        return Ok(None);
    }
    let mut signatures = Vec::with_capacity(wire.signatures.len());
    for signature in wire.signatures {
        // The function's name is not a parameter, even when it contains the same text.
        let mut cursor = signature.label.find('(').map_or(0, |index| index + 1);
        let mut parameters = Vec::with_capacity(signature.parameters.len());
        for parameter in signature.parameters {
            let label = match parameter.label {
                Label::Text(text) => signature.label[cursor..]
                    .find(&text)
                    .map(|index| {
                        let start = cursor + index;
                        start..start + text.len()
                    })
                    .unwrap_or(0..0),
                Label::Offsets([start, end]) => {
                    let start = byte(&signature.label, start, encoding);
                    start..byte(&signature.label, end, encoding).max(start)
                }
            };
            if !label.is_empty() {
                cursor = label.end;
            }
            parameters.push(Parameter {
                label,
                documentation: hover::documentation(parameter.documentation)?,
            });
        }
        signatures.push(Signature {
            label: signature.label,
            documentation: hover::documentation(signature.documentation)?,
            active_parameter: signature
                .active_parameter
                .filter(|index| *index < parameters.len()),
            parameters,
        });
    }
    let active_signature = wire.active_signature.unwrap_or(0).min(signatures.len() - 1);
    let active_parameter = wire
        .active_parameter
        .filter(|index| *index < signatures[active_signature].parameters.len());
    Ok(Some(Help {
        signatures,
        active_signature,
        active_parameter,
        raw,
    }))
}
pub async fn request(
    connection: Connection,
    uri: String,
    position: Position,
    trigger: Trigger,
    active: Option<&Help>,
) -> Result<Option<Help>, Error> {
    if connection.capabilities.signature_help.is_none() {
        return Err(Error::Unsupported);
    }
    let mut context = json!({"triggerKind":match trigger {Trigger::Invoked => 1, Trigger::Character(_) => 2, Trigger::ContentChange => 3}, "isRetrigger":active.is_some()});
    if let Trigger::Character(character) = trigger {
        context["triggerCharacter"] = json!(character.to_string());
    }
    if let Some(active) = active {
        context["activeSignatureHelp"] = active.raw.clone();
    }
    normalize(
        connection
            .router
            .request(
                "textDocument/signatureHelp",
                json!({"textDocument":{"uri":uri},"position":position,"context":context}),
            )
            .await?,
        connection.encoding,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::locations::tests::{answer, params, position, run};
    fn context(trigger: Trigger, active: Option<&Help>) -> Value {
        let mut params = params();
        let mut context = match trigger {
            Trigger::Invoked => json!({"triggerKind":1}),
            Trigger::Character(c) => json!({"triggerKind":2,"triggerCharacter":c.to_string()}),
            Trigger::ContentChange => json!({"triggerKind":3}),
        };
        context["isRetrigger"] = json!(active.is_some());
        if let Some(active) = active {
            context["activeSignatureHelp"] = active.raw.clone();
        }
        params["context"] = context;
        params
    }
    async fn help(encoding: Encoding, response: Value) -> Option<Help> {
        answer(
            encoding,
            response,
            "textDocument/signatureHelp",
            context(Trigger::Invoked, None),
            |connection| {
                request(
                    connection,
                    "file:///source.ts".into(),
                    position(),
                    Trigger::Invoked,
                    None,
                )
            },
        )
        .await
        .unwrap()
    }
    #[test]
    fn signature_and_parameter_string_documentation_preserve_literal_markup() {
        let help = normalize(json!({"signatures":[{"label":"f(x)","documentation":"*signature*", "parameters":[{"label":"x","documentation":"`parameter`"}]}]}), Encoding::Utf16).unwrap().unwrap();
        let signature = &help.signatures[0];
        assert_eq!(
            signature.documentation.as_ref().unwrap(),
            &Markup {
                kind: hover::MarkupKind::PlainText,
                text: "*signature*".into()
            }
        );
        assert_eq!(
            signature.parameters[0].documentation.as_ref().unwrap(),
            &Markup {
                kind: hover::MarkupKind::PlainText,
                text: "`parameter`".into()
            }
        );
    }
    #[test]
    fn signature_parameter_labels_become_byte_ranges_from_substrings_and_offsets() {
        run(async {
            for label in [json!("ế"), json!([2, 3])] {
                let actual = help(Encoding::Utf16, json!({"signatures":[{"label":"f(ế, b)","documentation":{"kind":"markdown","value":"doc"},"parameters":[{"label":label,"documentation":"parameter"},{"label":"b"}]}]})).await.unwrap();
                assert_eq!(actual.signatures[0].parameters[0].label, 2..5);
                assert_eq!(actual.signatures[0].parameters[1].label, 7..8);
                assert_eq!(
                    actual.signatures[0].documentation.as_ref().unwrap().text,
                    "doc"
                );
                assert_eq!(
                    actual.signatures[0].parameters[0]
                        .documentation
                        .as_ref()
                        .unwrap()
                        .text,
                    "parameter"
                );
            }
            let actual = help(Encoding::Utf8, json!({"signatures":[{"label":"f(ế, b)","parameters":[{"label":[3,4]},{"label":[7,999]},{"label":[8,2]},{"label":"missing"}]}]})).await.unwrap();
            let parameters = &actual.signatures[0].parameters;
            assert_eq!(parameters[0].label, 2..2);
            assert_eq!(parameters[1].label, 7..9);
            assert_eq!(parameters[2].label, 8..8);
            assert!(parameters[3].label.is_empty());
            for parameter in parameters {
                assert!(
                    actual.signatures[0]
                        .label
                        .is_char_boundary(parameter.label.start)
                );
                assert!(
                    actual.signatures[0]
                        .label
                        .is_char_boundary(parameter.label.end)
                );
            }
        });
    }
    #[test]
    fn signature_offset_labels_are_read_in_the_negotiated_encoding() {
        run(async {
            for (encoding, offsets) in [(Encoding::Utf8, [6, 9]), (Encoding::Utf16, [4, 5])] {
                let actual = help(
                    encoding,
                    json!({"signatures":[{"label":"f😀(ế)","parameters":[{"label":offsets}]}]}),
                )
                .await
                .unwrap();
                assert_eq!(actual.signatures[0].parameters[0].label, 6..9);
            }
        });
    }
    #[test]
    fn a_substring_label_is_searched_after_the_previous_parameter() {
        run(async {
            for (label, labels, expected) in [
                ("fix(x)", vec!["x"], std::iter::once(4..5).collect()),
                ("call(a, a)", vec!["a", "a"], vec![5..6, 8..9]),
            ] {
                let parameters = labels
                    .into_iter()
                    .map(|label| json!({"label":label}))
                    .collect::<Vec<_>>();
                let actual = help(
                    Encoding::Utf16,
                    json!({"signatures":[{"label":label,"parameters":parameters}]}),
                )
                .await
                .unwrap();
                assert_eq!(
                    actual.signatures[0]
                        .parameters
                        .iter()
                        .map(|parameter| parameter.label.clone())
                        .collect::<Vec<_>>(),
                    expected
                );
            }
        });
    }
    #[test]
    fn signature_active_indexes_are_clamped() {
        run(async {
            let actual = help(Encoding::Utf16, json!({"signatures":[{"label":"f()","activeParameter":0},{"label":"f(x)","parameters":[{"label":"x"}],"activeParameter":7}],"activeSignature":99,"activeParameter":9})).await.unwrap();
            assert_eq!(actual.active_signature, 1);
            assert_eq!(actual.active_parameter, None);
            assert!(
                actual
                    .signatures
                    .iter()
                    .all(|signature| signature.active_parameter.is_none())
            );
            let actual = help(Encoding::Utf16, json!({"signatures":[{"label":"f(x)","parameters":[{"label":"x"}],"activeParameter":0}],"activeParameter":0})).await.unwrap();
            assert_eq!(actual.active_signature, 0);
            assert_eq!(actual.active_parameter, Some(0));
            assert_eq!(actual.signatures[0].active_parameter, Some(0));
            for response in [Value::Null, json!({"signatures":[]})] {
                assert_eq!(help(Encoding::Utf16, response).await, None);
            }
        });
    }
    #[test]
    fn signature_context_carries_the_trigger_kind_and_character() {
        run(async {
            for trigger in [
                Trigger::Invoked,
                Trigger::Character('('),
                Trigger::Character('ế'),
                Trigger::ContentChange,
            ] {
                assert_eq!(
                    answer(
                        Encoding::Utf16,
                        Value::Null,
                        "textDocument/signatureHelp",
                        context(trigger, None),
                        move |connection| request(
                            connection,
                            "file:///source.ts".into(),
                            position(),
                            trigger,
                            None
                        )
                    )
                    .await
                    .unwrap(),
                    None
                );
            }
        });
    }
    #[test]
    fn a_retrigger_sends_the_previous_help_back_unchanged() {
        run(async {
            let raw = json!({"signatures":[{"label":"f(x)","parameters":[{"label":[2,3]}],"serverExtension":{"id":17}}],"activeSignature":100,"activeParameter":20,"custom":["retained",null]});
            let active = help(Encoding::Utf16, raw.clone()).await.unwrap();
            assert_eq!(active.raw, raw);
            let expected = context(Trigger::ContentChange, Some(&active));
            assert_eq!(
                answer(
                    Encoding::Utf16,
                    Value::Null,
                    "textDocument/signatureHelp",
                    expected,
                    move |connection| async move {
                        request(
                            connection,
                            "file:///source.ts".into(),
                            position(),
                            Trigger::ContentChange,
                            Some(&active),
                        )
                        .await
                    }
                )
                .await
                .unwrap(),
                None
            );
        });
    }
}
