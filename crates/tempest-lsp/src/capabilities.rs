//! Static capabilities negotiated by one server connection.
use serde_json::{Value, json};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServerCapabilities {
    pub hover: bool,
    pub definition: bool,
    pub type_definition: bool,
    pub implementation: bool,
    pub document_highlight: bool,
    pub document_symbol: bool,
    pub workspace_symbol: bool,
    pub signature_help: Option<SignatureOptions>,
    pub completion: Option<CompletionOptions>,
    pub references: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionOptions {
    pub trigger: Vec<char>,
    pub resolve: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SignatureOptions {
    pub trigger: Vec<char>,
    pub retrigger: Vec<char>,
}
impl ServerCapabilities {
    pub fn parse(value: &Value) -> Self {
        let supported = |key| matches!(&value[key], Value::Bool(true) | Value::Object(_));
        let characters = |value: &Value| -> Option<Vec<char>> {
            value
                .as_array()?
                .iter()
                .map(|value| {
                    let mut chars = value.as_str()?.chars();
                    let character = chars.next()?;
                    chars.next().is_none().then_some(character)
                })
                .collect()
        };
        let signature_help = value["signatureHelpProvider"]
            .as_object()
            .and_then(|options| {
                Some(SignatureOptions {
                    trigger: options
                        .get("triggerCharacters")
                        .map(&characters)
                        .unwrap_or(Some(Vec::new()))?,
                    retrigger: options
                        .get("retriggerCharacters")
                        .map(&characters)
                        .unwrap_or(Some(Vec::new()))?,
                })
            });
        let completion = value["completionProvider"].as_object().and_then(|options| {
            Some(CompletionOptions {
                trigger: options
                    .get("triggerCharacters")
                    .map(&characters)
                    .unwrap_or(Some(Vec::new()))?,
                resolve: options
                    .get("resolveProvider")
                    .map(Value::as_bool)
                    .unwrap_or(Some(false))?,
            })
        });
        Self {
            hover: supported("hoverProvider"),
            definition: supported("definitionProvider"),
            type_definition: supported("typeDefinitionProvider"),
            implementation: supported("implementationProvider"),
            document_highlight: supported("documentHighlightProvider"),
            document_symbol: supported("documentSymbolProvider"),
            workspace_symbol: supported("workspaceSymbolProvider"),
            signature_help,
            completion,
            references: supported("referencesProvider"),
        }
    }
}
pub fn client() -> Value {
    json!({
        "general":{"positionEncodings":["utf-8","utf-16"]},
        "textDocument":{
            "synchronization":{"didSave":true},
            "publishDiagnostics":{"versionSupport":true,"tagSupport":{"valueSet":[1,2]}},
            "definition":{"linkSupport":true},
            "hover":{"contentFormat":["markdown","plaintext"]},
            "completion":{
                "completionItem":{
                    "snippetSupport":true,
                    "documentationFormat":["markdown","plaintext"],
                    "deprecatedSupport":true,
                    "tagSupport":{"valueSet":[1]},
                    "labelDetailsSupport":true,
                    "insertReplaceSupport":false
                },
                "contextSupport":true
            },
            "signatureHelp":{
                "signatureInformation":{
                    "documentationFormat":["markdown","plaintext"],
                    "parameterInformation":{"labelOffsetSupport":true},
                    "activeParameterSupport":true
                },
                "contextSupport":true
            },
            "typeDefinition":{"linkSupport":true},
            "implementation":{"linkSupport":true},
            "documentHighlight":{},
            "documentSymbol":{"hierarchicalDocumentSymbolSupport":true},
            "references":{}
        },
        "workspace":{"symbol":{}},
        "window":{"workDoneProgress":true}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completion_options_read_trigger_characters_and_resolve() {
        assert_eq!(
            ServerCapabilities::parse(&json!({"completionProvider":{
                "triggerCharacters":[".","ế"],"resolveProvider":true
            }}))
            .completion,
            Some(CompletionOptions {
                trigger: vec!['.', 'ế'],
                resolve: true
            })
        );
    }
    #[test]
    fn a_missing_resolve_provider_reads_as_false() {
        assert_eq!(
            ServerCapabilities::parse(&json!({"completionProvider":{}})).completion,
            Some(CompletionOptions::default())
        );
    }
    #[test]
    fn a_malformed_completion_capability_reads_as_absent() {
        for value in [
            json!(true),
            json!(null),
            json!([]),
            json!(3),
            json!({"triggerCharacters":null}),
            json!({"triggerCharacters":["ab"]}),
            json!({"triggerCharacters":[3]}),
            json!({"resolveProvider":"true"}),
        ] {
            assert!(
                ServerCapabilities::parse(&json!({"completionProvider":value}))
                    .completion
                    .is_none()
            );
        }
    }

    #[test]
    fn client_advertises_both_diagnostic_tags() {
        assert_eq!(
            client()["textDocument"]["publishDiagnostics"]["tagSupport"]["valueSet"],
            json!([1, 2])
        );
    }

    fn providers(value: Value) -> Value {
        [
            "hoverProvider",
            "definitionProvider",
            "typeDefinitionProvider",
            "implementationProvider",
            "documentHighlightProvider",
            "documentSymbolProvider",
            "workspaceSymbolProvider",
            "referencesProvider",
        ]
        .into_iter()
        .map(|key| (key.to_owned(), value.clone()))
        .collect()
    }
    #[test]
    fn boolean_and_object_capabilities_both_read_as_supported() {
        for value in [json!(true), json!({})] {
            let caps = ServerCapabilities::parse(&providers(value));
            assert!(
                caps.hover
                    && caps.definition
                    && caps.type_definition
                    && caps.implementation
                    && caps.document_highlight
                    && caps.document_symbol
                    && caps.workspace_symbol
                    && caps.references
            );
        }
    }
    #[test]
    fn absent_false_and_null_capabilities_read_as_unsupported() {
        for value in [json!({}), providers(json!(false)), providers(Value::Null)] {
            assert_eq!(
                ServerCapabilities::parse(&value),
                ServerCapabilities::default()
            );
        }
    }
    #[test]
    fn signature_trigger_and_retrigger_characters_are_read() {
        let caps = ServerCapabilities::parse(&json!({"signatureHelpProvider":{
            "triggerCharacters":["(",",","ế"],"retriggerCharacters":[")"]}}));
        assert_eq!(
            caps.signature_help,
            Some(SignatureOptions {
                trigger: vec!['(', ',', 'ế'],
                retrigger: vec![')']
            })
        );
        assert_eq!(
            ServerCapabilities::parse(&json!({"signatureHelpProvider":{}})).signature_help,
            Some(SignatureOptions::default())
        );
    }
    #[test]
    fn a_malformed_capability_does_not_fail_the_handshake() {
        for value in [json!(3), json!([]), json!("true")] {
            let mut fields = providers(value.clone());
            fields["signatureHelpProvider"] = value;
            fields["hoverProvider"] = json!(true);
            let caps = ServerCapabilities::parse(&fields);
            assert!(caps.hover);
            assert!(!caps.implementation);
            assert!(caps.signature_help.is_none());
        }
        for value in [
            json!({"triggerCharacters":["ab"]}),
            json!({"triggerCharacters":null}),
            json!({"retriggerCharacters":[3]}),
        ] {
            assert!(
                ServerCapabilities::parse(&json!({"signatureHelpProvider":value}))
                    .signature_help
                    .is_none()
            );
        }
    }
    #[test]
    fn the_client_advertises_no_dynamic_registration() {
        fn check(value: &Value) {
            match value {
                Value::Object(map) => {
                    for (key, value) in map {
                        assert_ne!(key, "dynamicRegistration");
                        assert_ne!(key, "resolveSupport");
                        check(value);
                    }
                }
                Value::Array(values) => {
                    for value in values {
                        check(value);
                    }
                }
                _ => (),
            }
        }
        check(&client());
    }

    #[test]
    fn the_client_advertises_references() {
        assert_eq!(client()["textDocument"]["references"], json!({}));
    }
}
