//! Range-scoped inlay hints and TypeScript server preferences.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Type,
    Parameter,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hint {
    pub position: Position,
    pub label: String,
    pub kind: Kind,
    pub padding_left: bool,
    pub padding_right: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preferences {
    pub parameter_names: bool,
    pub variable_types: bool,
    pub return_types: bool,
    pub enum_values: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wire {
    position: Position,
    label: Label,
    kind: Option<u32>,
    #[serde(default)]
    padding_left: bool,
    #[serde(default)]
    padding_right: bool,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Label {
    Text(String),
    Parts(Vec<LabelPart>),
}

#[derive(Deserialize)]
struct LabelPart {
    value: String,
}

pub fn configuration(preferences: &Preferences) -> Value {
    let hints = json!({
        "includeInlayParameterNameHints": if preferences.parameter_names { "literals" } else { "none" },
        "includeInlayParameterNameHintsWhenArgumentMatchesName": false,
        "includeInlayVariableTypeHints": preferences.variable_types,
        "includeInlayVariableTypeHintsWhenTypeMatchesName": false,
        "includeInlayFunctionParameterTypeHints": false,
        "includeInlayPropertyDeclarationTypeHints": false,
        "includeInlayFunctionLikeReturnTypeHints": preferences.return_types,
        "includeInlayEnumMemberValueHints": preferences.enum_values
    });
    json!({"settings":{
        "completions":{"completeFunctionCalls":true},
        "typescript":{"inlayHints":hints},
        "javascript":{"inlayHints":hints}
    }})
}

pub fn normalize(result: Value) -> Result<Vec<Hint>, Error> {
    if result.is_null() {
        return Ok(Vec::new());
    }
    let hints: Vec<Wire> =
        serde_json::from_value(result).map_err(|error| Error::Protocol(error.to_string()))?;
    hints
        .into_iter()
        .map(|hint| {
            let kind = match hint.kind {
                Some(1) => Kind::Type,
                Some(2) => Kind::Parameter,
                None => Kind::Other,
                _ => return Err(Error::Protocol("unknown inlay hint kind".into())),
            };
            let label = match hint.label {
                Label::Text(text) => text,
                Label::Parts(parts) => parts.into_iter().map(|part| part.value).collect(),
            };
            Ok(Hint {
                position: hint.position,
                label,
                kind,
                padding_left: hint.padding_left,
                padding_right: hint.padding_right,
            })
        })
        .collect()
}

pub async fn request(
    connection: Connection,
    uri: String,
    range: Range,
) -> Result<Vec<Hint>, Error> {
    if !connection.capabilities.inlay_hint {
        return Err(Error::Unsupported);
    }
    normalize(
        connection
            .router
            .request(
                "textDocument/inlayHint",
                json!({"textDocument":{"uri":uri},"range":range}),
            )
            .await?,
    )
}

pub async fn configure(connection: &Connection, preferences: &Preferences) -> Result<(), Error> {
    connection
        .router
        .notify(
            "workspace/didChangeConfiguration",
            configuration(preferences),
        )
        .await
}

pub(crate) fn register(
    router: &crate::rpc::Router,
    server: crate::lifecycle::ServerId,
    events: &tokio::sync::mpsc::UnboundedSender<crate::lifecycle::Event>,
) {
    let events = events.clone();
    router.register_request_handler("workspace/inlayHint/refresh", move |_| {
        let _ = events.send(crate::lifecycle::Event::InlayHintRefresh { server });
        Ok(Value::Null)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{connection, run},
        test_support::FakeServer,
    };
    use std::sync::Arc;

    const URI: &str = "file:///project/probe.ts";
    const RANGE: Range = Range {
        start: Position {
            line: 1,
            character: 2,
        },
        end: Position {
            line: 3,
            character: 4,
        },
    };

    fn pair(inlay_hint: bool) -> (Connection, FakeServer) {
        let (mut connection, peer) = connection(Encoding::Utf16, false);
        Arc::make_mut(&mut connection.capabilities).inlay_hint = inlay_hint;
        (connection, peer)
    }

    #[test]
    fn request_carries_the_document_and_range() {
        run(async {
            let (connection, mut peer) = pair(true);
            let task = tokio::spawn(request(connection, URI.into(), RANGE));
            let sent = peer.receive().await.unwrap().unwrap();
            assert_eq!(
                sent,
                json!({
                    "jsonrpc":"2.0", "id":sent["id"], "method":"textDocument/inlayHint",
                    "params":{"textDocument":{"uri":URI},"range":{
                        "start":{"line":1,"character":2},"end":{"line":3,"character":4}
                    }}
                })
            );
            peer.send(json!({"jsonrpc":"2.0","id":sent["id"],"result":[{
                "position":{"line":2,"character":3},"label":"timeout:","kind":2
            }]}))
            .await
            .unwrap();
            assert_eq!(
                task.await.unwrap().unwrap(),
                [Hint {
                    position: Position {
                        line: 2,
                        character: 3
                    },
                    label: "timeout:".into(),
                    kind: Kind::Parameter,
                    padding_left: false,
                    padding_right: false,
                }]
            );
        });
    }

    #[test]
    fn unsupported_request_sends_nothing() {
        run(async {
            let (connection, mut peer) = pair(false);
            assert_eq!(
                request(connection.clone(), URI.into(), RANGE).await,
                Err(Error::Unsupported)
            );
            connection
                .router
                .notify("test/barrier", json!({}))
                .await
                .unwrap();
            assert_eq!(
                peer.receive().await.unwrap().unwrap()["method"],
                "test/barrier"
            );
        });
    }

    #[test]
    fn null_and_empty_arrays_have_no_hints() {
        for result in [Value::Null, json!([])] {
            assert!(normalize(result).unwrap().is_empty());
        }
    }

    #[test]
    fn label_parts_are_joined_in_wire_order() {
        let hints = normalize(json!([{
            "position":{"line":0,"character":0},"kind":1,
            "label":[{"value":": "},{"value":"Type","location":{
                "uri":URI,"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":4}}
            }}]
        }]))
        .unwrap();
        assert_eq!(hints[0].label, ": Type");
        assert_eq!(hints[0].kind, Kind::Type);
    }

    #[test]
    fn missing_kind_is_other() {
        let hints = normalize(json!([{
            "position":{"line":0,"character":0},"label":" = 0"
        }]))
        .unwrap();
        assert_eq!(hints[0].kind, Kind::Other);
    }

    #[test]
    fn padding_defaults_to_false_and_preserves_explicit_values() {
        let hints = normalize(json!([
            {"position":{"line":0,"character":0},"label":"a"},
            {"position":{"line":0,"character":1},"label":"b","paddingLeft":true,"paddingRight":false},
            {"position":{"line":0,"character":2},"label":"c","paddingRight":true}
        ])).unwrap();
        assert_eq!(
            hints
                .iter()
                .map(|hint| (hint.padding_left, hint.padding_right))
                .collect::<Vec<_>>(),
            [(false, false), (true, false), (false, true)]
        );
    }

    #[test]
    fn malformed_hints_are_protocol_errors() {
        for result in [
            json!({}),
            json!([{"label":"missing position"}]),
            json!([{"position":{"line":0,"character":0},"label":[{"value":5}]}]),
            json!([{"position":{"line":0,"character":0},"label":"x","kind":3}]),
        ] {
            assert!(matches!(normalize(result), Err(Error::Protocol(_))));
        }
    }

    #[test]
    fn remote_errors_are_preserved() {
        run(async {
            let (connection, mut peer) = pair(true);
            let task = tokio::spawn(request(connection, URI.into(), RANGE));
            let sent = peer.receive().await.unwrap().unwrap();
            peer.send(json!({"jsonrpc":"2.0","id":sent["id"],"error":{"code":-32602,"message":"Invalid range"}}))
                .await.unwrap();
            assert!(matches!(task.await.unwrap(), Err(Error::Remote(error))
                if error.code == -32602 && error.message == "Invalid range"));
        });
    }

    #[test]
    fn configuration_preserves_completion_and_disables_hints_by_default() {
        let config = configuration(&Preferences::default());
        let settings = &config["settings"];
        assert_eq!(
            settings["completions"],
            json!({"completeFunctionCalls":true})
        );
        assert_eq!(settings["typescript"], settings["javascript"]);
        assert_eq!(
            settings["typescript"]["inlayHints"],
            json!({
                "includeInlayParameterNameHints":"none",
                "includeInlayParameterNameHintsWhenArgumentMatchesName":false,
                "includeInlayVariableTypeHints":false,
                "includeInlayVariableTypeHintsWhenTypeMatchesName":false,
                "includeInlayFunctionParameterTypeHints":false,
                "includeInlayPropertyDeclarationTypeHints":false,
                "includeInlayFunctionLikeReturnTypeHints":false,
                "includeInlayEnumMemberValueHints":false
            })
        );
    }

    #[test]
    fn each_preference_changes_only_its_own_key_in_both_languages() {
        for (preferences, key, value) in [
            (
                Preferences {
                    parameter_names: true,
                    ..Default::default()
                },
                "includeInlayParameterNameHints",
                json!("literals"),
            ),
            (
                Preferences {
                    variable_types: true,
                    ..Default::default()
                },
                "includeInlayVariableTypeHints",
                json!(true),
            ),
            (
                Preferences {
                    return_types: true,
                    ..Default::default()
                },
                "includeInlayFunctionLikeReturnTypeHints",
                json!(true),
            ),
            (
                Preferences {
                    enum_values: true,
                    ..Default::default()
                },
                "includeInlayEnumMemberValueHints",
                json!(true),
            ),
        ] {
            let mut expected = configuration(&Preferences::default());
            for language in ["javascript", "typescript"] {
                expected["settings"][language]["inlayHints"][key] = value.clone();
            }
            assert_eq!(configuration(&preferences), expected);
        }
    }
}
