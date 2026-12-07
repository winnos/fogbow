//! Completion items with lossless server data for deferred resolution.
use crate::{
    hover::{self, Markup},
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub label_detail: Option<String>,
    pub label_description: Option<String>,
    pub kind: u32,
    pub detail: Option<String>,
    pub documentation: Option<Markup>,
    pub deprecated: bool,
    pub preselect: bool,
    pub sort_text: Option<String>,
    pub filter_text: Option<String>,
    pub insert: String,
    pub snippet: bool,
    pub edit: Option<(Range, String)>,
    pub additional: Vec<(Range, String)>,
    pub raw: Arc<Value>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct List {
    pub items: Vec<Item>,
    pub incomplete: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Invoked,
    Character(char),
    Incomplete,
}
#[derive(Deserialize)]
struct LabelDetails {
    detail: Option<String>,
    description: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TextEdit {
    range: Range,
    new_text: String,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Edit {
    Text(TextEdit),
    InsertReplace {
        insert: Range,
        #[serde(rename = "replace")]
        _replace: Range,
        #[serde(rename = "newText")]
        new_text: String,
    },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireItem {
    label: String,
    label_details: Option<LabelDetails>,
    kind: Option<u32>,
    detail: Option<String>,
    documentation: Option<Value>,
    #[serde(default)]
    deprecated: bool,
    #[serde(default)]
    tags: Option<Vec<u32>>,
    #[serde(default)]
    preselect: bool,
    sort_text: Option<String>,
    filter_text: Option<String>,
    insert_text: Option<String>,
    insert_text_format: Option<u32>,
    text_edit: Option<Edit>,
    #[serde(default)]
    additional_text_edits: Option<Vec<TextEdit>>,
}
fn item(raw: Value) -> Result<Item, Error> {
    let wire: WireItem =
        serde_json::from_value(raw.clone()).map_err(|error| Error::Protocol(error.to_string()))?;
    let (label_detail, label_description) = wire
        .label_details
        .map(|details| (details.detail, details.description))
        .unwrap_or_default();
    Ok(Item {
        insert: wire.insert_text.unwrap_or_else(|| wire.label.clone()),
        label: wire.label,
        label_detail,
        label_description,
        kind: wire.kind.unwrap_or(0),
        detail: wire.detail,
        documentation: hover::documentation(wire.documentation)?,
        deprecated: wire.deprecated || wire.tags.unwrap_or_default().contains(&1),
        preselect: wire.preselect,
        sort_text: wire.sort_text,
        filter_text: wire.filter_text,
        snippet: wire.insert_text_format == Some(2),
        edit: wire.text_edit.map(|edit| match edit {
            Edit::Text(edit) => (edit.range, edit.new_text),
            Edit::InsertReplace {
                insert, new_text, ..
            } => (insert, new_text),
        }),
        additional: wire
            .additional_text_edits
            .unwrap_or_default()
            .into_iter()
            .map(|edit| (edit.range, edit.new_text))
            .collect(),
        raw: Arc::new(raw),
    })
}
fn normalize(raw: Value) -> Result<List, Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireList {
        items: Vec<Value>,
        is_incomplete: bool,
    }
    let (items, incomplete) = match raw {
        Value::Null => (Vec::new(), false),
        Value::Array(items) => (items, false),
        value => {
            let list: WireList = serde_json::from_value(value)
                .map_err(|error| Error::Protocol(error.to_string()))?;
            (list.items, list.is_incomplete)
        }
    };
    Ok(List {
        items: items.into_iter().map(item).collect::<Result<_, _>>()?,
        incomplete,
    })
}
pub async fn request(
    connection: Connection,
    uri: String,
    position: Position,
    trigger: Trigger,
) -> Result<List, Error> {
    if connection.capabilities.completion.is_none() {
        return Err(Error::Unsupported);
    }
    let mut context = json!({"triggerKind":match trigger {
        Trigger::Invoked => 1, Trigger::Character(_) => 2, Trigger::Incomplete => 3
    }});
    if let Trigger::Character(character) = trigger {
        context["triggerCharacter"] = json!(character.to_string());
    }
    normalize(
        connection
            .router
            .request(
                "textDocument/completion",
                json!({"textDocument":{"uri":uri},"position":position,"context":context}),
            )
            .await?,
    )
}
pub async fn resolve(connection: Connection, raw: &Value) -> Result<Item, Error> {
    if !connection
        .capabilities
        .completion
        .as_ref()
        .is_some_and(|options| options.resolve)
    {
        return Err(Error::Unsupported);
    }
    item(
        connection
            .router
            .request("completionItem/resolve", raw.clone())
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capabilities::{CompletionOptions, ServerCapabilities},
        lifecycle::Encoding,
        locations::tests::{position, range, run},
        rpc::Router,
        test_support::FakeServer,
    };
    use std::future::Future;

    fn connection(options: Option<CompletionOptions>) -> (Connection, FakeServer) {
        let (client, peer) = FakeServer::pair();
        let (reader, writer) = tokio::io::split(client);
        let (router, _) = Router::start(reader, writer, None);
        (
            Connection {
                router,
                encoding: Encoding::Utf16,
                capabilities: Arc::new(ServerCapabilities {
                    completion: options,
                    ..Default::default()
                }),
                generation: 1,
                process_id: 0,
            },
            peer,
        )
    }
    async fn answer<T: Send + 'static, F: Future<Output = Result<T, Error>> + Send + 'static>(
        response: Value,
        method: &str,
        params: Value,
        call: impl FnOnce(Connection) -> F,
    ) -> Result<T, Error> {
        let (connection, mut peer) = connection(Some(CompletionOptions {
            resolve: true,
            ..Default::default()
        }));
        let task = tokio::spawn(call(connection));
        let message = peer.receive().await.unwrap().unwrap();
        assert_eq!(message["method"], method);
        assert_eq!(message["params"], params);
        peer.send(json!({"jsonrpc":"2.0","id":message["id"],"result":response}))
            .await
            .unwrap();
        task.await.unwrap()
    }
    async fn list(response: Value) -> Result<List, Error> {
        answer(
            response,
            "textDocument/completion",
            json!({"textDocument":{"uri":"file:///source.ts"},
            "position":position(),"context":{"triggerKind":1}}),
            |connection| {
                Box::pin(request(
                    connection,
                    "file:///source.ts".into(),
                    position(),
                    Trigger::Invoked,
                ))
            },
        )
        .await
    }
    #[test]
    fn completion_accepts_an_item_array_a_list_and_null() {
        run(async {
            for (response, incomplete, count) in [
                (json!([{"label":"name"}]), false, 1),
                (
                    json!({"items":[{"label":"name"}],"isIncomplete":true}),
                    true,
                    1,
                ),
                (Value::Null, false, 0),
            ] {
                let actual = list(response).await.unwrap();
                assert_eq!(actual.incomplete, incomplete);
                assert_eq!(actual.items.len(), count);
            }
        });
    }
    #[test]
    fn an_absent_completion_kind_is_unknown() {
        run(async {
            let actual = list(json!([
                {"label":"absent"},
                {"label":"null","kind":null},
                {"label":"text","kind":1},
                {"label":"unknown","kind":999}
            ]))
            .await
            .unwrap();
            assert_eq!(
                actual
                    .items
                    .iter()
                    .map(|item| item.kind)
                    .collect::<Vec<_>>(),
                [0, 0, 1, 999]
            );
        });
    }
    #[test]
    fn null_optional_arrays_are_absent_in_lists_and_resolve_answers() {
        run(async {
            for raw in [
                json!({"label":"name","tags":null}),
                json!({"label":"name","additionalTextEdits":null}),
                json!({"label":"name","tags":null,"additionalTextEdits":null,"commitCharacters":null}),
            ] {
                let listed = list(json!([raw.clone()])).await;
                assert!(listed.is_ok(), "null arrays must be absent: {listed:?}");
                let listed = listed.unwrap().items.remove(0);
                assert!(!listed.deprecated);
                assert!(listed.additional.is_empty());
                assert_eq!(*listed.raw, raw);
                let resolved = answer(
                    raw.clone(),
                    "completionItem/resolve",
                    json!({"label":"name"}),
                    |connection| {
                        Box::pin(async move { resolve(connection, &json!({"label":"name"})).await })
                    },
                )
                .await;
                assert!(
                    resolved.is_ok(),
                    "null resolve arrays must be absent: {resolved:?}"
                );
                let resolved = resolved.unwrap();
                assert!(!resolved.deprecated);
                assert!(resolved.additional.is_empty());
                assert_eq!(*resolved.raw, raw);
            }
            for field in ["tags", "additionalTextEdits"] {
                for value in [json!("bad"), json!(3), json!({}), json!([null])] {
                    let mut raw = json!({"label":"name"});
                    raw[field] = value;
                    assert!(matches!(
                        list(json!([raw.clone()])).await,
                        Err(Error::Protocol(_))
                    ));
                    assert!(matches!(
                        answer(
                            raw,
                            "completionItem/resolve",
                            json!({"label":"name"}),
                            |connection| Box::pin(async move {
                                resolve(connection, &json!({"label":"name"})).await
                            })
                        )
                        .await,
                        Err(Error::Protocol(_))
                    ));
                }
            }
        });
    }
    #[test]
    fn insert_text_falls_back_to_the_label() {
        run(async {
            let actual =
                list(json!([{"label":"fallback"},{"label":"label","insertText":"inserted"}]))
                    .await
                    .unwrap();
            assert_eq!(actual.items[0].insert, "fallback");
            assert_eq!(actual.items[1].insert, "inserted");
        });
    }
    #[test]
    fn snippet_format_is_read() {
        run(async {
            let actual = list(
                json!([{"label":"call","insertTextFormat":2,"insertText":"call(${1:value})"},
                {"label":"plain","insertTextFormat":1}]),
            )
            .await
            .unwrap();
            assert!(actual.items[0].snippet);
            assert_eq!(actual.items[0].insert, "call(${1:value})");
            assert!(!actual.items[1].snippet);
        });
    }
    #[test]
    fn a_text_edit_is_kept_and_an_insert_replace_edit_uses_its_insert_range() {
        run(async {
            let actual = list(json!([
                {"label":"a","textEdit":{"range":range(2),"newText":"main"},
                    "additionalTextEdits":[{"range":range(9),"newText":"import"}]},
                {"label":"b","textEdit":{"insert":range(3),"replace":range(7),"newText":"insert"}}
            ]))
            .await
            .unwrap();
            assert_eq!(
                actual.items[0].edit,
                Some((serde_json::from_value(range(2)).unwrap(), "main".into()))
            );
            assert_eq!(
                actual.items[0].additional,
                vec![(serde_json::from_value(range(9)).unwrap(), "import".into())]
            );
            assert_eq!(
                actual.items[1].edit,
                Some((serde_json::from_value(range(3)).unwrap(), "insert".into()))
            );
        });
    }
    #[test]
    fn deprecated_field_and_tag_both_mark_an_item() {
        run(async {
            let actual = list(
                json!([{"label":"field","deprecated":true}, {"label":"tag","tags":[1]},
                {"label":"plain"}]),
            )
            .await
            .unwrap();
            assert_eq!(
                actual
                    .items
                    .iter()
                    .map(|item| item.deprecated)
                    .collect::<Vec<_>>(),
                [true, true, false]
            );
        });
    }
    #[test]
    fn label_details_are_read() {
        run(async {
            let actual = list(
                json!([{"label":"name", "labelDetails":{"detail":"(value)","description":"module"},
                "kind":3,"detail":"signature","documentation":{"kind":"markdown","value":"**doc**"},
                "preselect":true,"sortText":"001","filterText":"filter"}]),
            )
            .await
            .unwrap();
            let item = &actual.items[0];
            assert_eq!(item.label_detail.as_deref(), Some("(value)"));
            assert_eq!(item.label_description.as_deref(), Some("module"));
            assert_eq!(item.kind, 3);
            assert_eq!(item.detail.as_deref(), Some("signature"));
            assert_eq!(
                item.documentation.as_ref().unwrap(),
                &Markup {
                    kind: hover::MarkupKind::Markdown,
                    text: "**doc**".into()
                }
            );
            assert!(item.preselect);
            assert_eq!(item.sort_text.as_deref(), Some("001"));
            assert_eq!(item.filter_text.as_deref(), Some("filter"));
        });
    }
    #[test]
    fn the_trigger_kind_and_character_are_sent() {
        run(async {
            for (trigger, context) in [
                (Trigger::Invoked, json!({"triggerKind":1})),
                (
                    Trigger::Character('ế'),
                    json!({"triggerKind":2,"triggerCharacter":"ế"}),
                ),
                (Trigger::Incomplete, json!({"triggerKind":3})),
            ] {
                answer(
                    Value::Null,
                    "textDocument/completion",
                    json!({"textDocument":{"uri":"file:///source.ts"},
                    "position":position(),"context":context}),
                    move |connection| {
                        Box::pin(request(
                            connection,
                            "file:///source.ts".into(),
                            position(),
                            trigger,
                        ))
                    },
                )
                .await
                .unwrap();
            }
        });
    }
    #[test]
    fn resolve_sends_the_raw_item_back_unchanged() {
        run(async {
            let raw = json!({"label":"name","data":{"position":[4,17]},"extension":[null,"kept"]});
            let original = list(json!([raw])).await.unwrap().items.remove(0);
            assert_eq!(*original.raw, raw);
            let expected = raw.clone();
            let actual = answer(
                json!({"label":"name","documentation":"*literal*"}),
                "completionItem/resolve",
                expected,
                move |connection| Box::pin(async move { resolve(connection, &original.raw).await }),
            )
            .await
            .unwrap();
            assert_eq!(
                actual.documentation.unwrap().kind,
                hover::MarkupKind::PlainText
            );
        });
    }
    async fn unsupported(options: Option<CompletionOptions>, resolving: bool) {
        let (connection, mut peer) = connection(options);
        let result = if resolving {
            resolve(connection.clone(), &json!({"label":"x"}))
                .await
                .map(|_| ())
        } else {
            request(
                connection.clone(),
                "file:///source.ts".into(),
                position(),
                Trigger::Invoked,
            )
            .await
            .map(|_| ())
        };
        assert_eq!(result, Err(Error::Unsupported));
        // A barrier proves no request was queued before the unsupported result.
        connection
            .router
            .notify("test/barrier", json!({}))
            .await
            .unwrap();
        assert_eq!(
            peer.receive().await.unwrap().unwrap()["method"],
            "test/barrier"
        );
    }
    #[test]
    fn an_absent_completion_capability_sends_nothing() {
        run(unsupported(None, false));
    }
    #[test]
    fn resolve_without_a_resolve_provider_sends_nothing() {
        run(async {
            unsupported(None, true).await;
            unsupported(Some(CompletionOptions::default()), true).await;
        });
    }
    #[test]
    fn a_malformed_answer_is_a_protocol_error() {
        run(async {
            for response in [
                json!(3),
                json!({}),
                json!([{}]),
                json!([{"label":3}]),
                json!({"items":[],"isIncomplete":"yes"}),
                json!([{"label":"x","textEdit":{"newText":"x"}}]),
                json!([{"label":"x","additionalTextEdits":[{}]}]),
                json!([{"label":"x","documentation":{"kind":"bad","value":"doc"}}]),
            ] {
                assert!(matches!(list(response).await, Err(Error::Protocol(_))));
            }
            assert!(matches!(
                answer(
                    Value::Null,
                    "completionItem/resolve",
                    json!({"label":"x"}),
                    |connection| Box::pin(async move {
                        resolve(connection, &json!({"label":"x"})).await
                    })
                )
                .await,
                Err(Error::Protocol(_))
            ));
        });
    }
    #[test]
    fn dropping_a_pending_completion_sends_cancel_request() {
        run(async {
            let (connection, mut peer) = connection(Some(CompletionOptions::default()));
            let task = tokio::spawn(request(
                connection.clone(),
                "file:///source.ts".into(),
                position(),
                Trigger::Invoked,
            ));
            let message = peer.receive().await.unwrap().unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            assert_eq!(
                peer.receive().await.unwrap().unwrap(),
                json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":message["id"]}})
            );
        });
    }
}
