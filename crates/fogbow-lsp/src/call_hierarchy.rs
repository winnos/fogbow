//! Prepare and follow call hierarchy items while preserving opaque server data.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Debug, Deserialize)]
#[serde(try_from = "Value")]
pub struct Item {
    pub name: String,
    pub kind: u32,
    pub detail: Option<String>,
    pub deprecated: bool,
    pub uri: String,
    pub range: Range,
    pub selection_range: Range,
    pub raw: Arc<Value>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Incoming {
    pub from: Item,
    pub from_ranges: Vec<Range>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outgoing {
    pub to: Item,
    pub from_ranges: Vec<Range>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireItem {
    name: String,
    kind: u32,
    detail: Option<String>,
    deprecated: Option<bool>,
    tags: Option<Vec<u32>>,
    uri: String,
    range: Range,
    selection_range: Range,
}

impl TryFrom<Value> for Item {
    type Error = serde_json::Error;

    fn try_from(raw: Value) -> Result<Self, Self::Error> {
        if !raw.is_object() {
            return Err(serde::de::Error::custom(
                "expected a call hierarchy item object",
            ));
        }
        let wire = WireItem::deserialize(&raw)?;
        Ok(Self {
            name: wire.name,
            kind: wire.kind,
            detail: wire.detail,
            deprecated: wire.deprecated == Some(true)
                || wire.tags.is_some_and(|tags| tags.contains(&1)),
            uri: wire.uri,
            range: wire.range,
            selection_range: wire.selection_range,
            raw: Arc::new(raw),
        })
    }
}

pub async fn prepare(
    connection: Connection,
    uri: String,
    position: Position,
) -> Result<Vec<Item>, Error> {
    if !connection.capabilities.call_hierarchy {
        return Err(Error::Unsupported);
    }
    let result = connection
        .router
        .request(
            "textDocument/prepareCallHierarchy",
            json!({"textDocument":{"uri":uri},"position":position}),
        )
        .await?;
    let items = match result {
        Value::Null => Vec::new(),
        Value::Array(items) => items,
        item => vec![item],
    };
    items
        .into_iter()
        .map(|item| Item::try_from(item).map_err(|error| Error::Protocol(error.to_string())))
        .collect()
}

pub async fn incoming(connection: Connection, item: &Value) -> Result<Vec<Incoming>, Error> {
    calls(connection, item, "callHierarchy/incomingCalls").await
}

pub async fn outgoing(connection: Connection, item: &Value) -> Result<Vec<Outgoing>, Error> {
    calls(connection, item, "callHierarchy/outgoingCalls").await
}

async fn calls<T: DeserializeOwned>(
    connection: Connection,
    item: &Value,
    method: &str,
) -> Result<Vec<T>, Error> {
    if !connection.capabilities.call_hierarchy {
        return Err(Error::Unsupported);
    }
    let result = connection
        .router
        .request(method, json!({"item":item}))
        .await?;
    serde_json::from_value::<Option<Vec<T>>>(result)
        .map(Option::unwrap_or_default)
        .map_err(|error| Error::Protocol(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{connection, position, range, run},
        rpc::ResponseError,
        test_support::FakeServer,
    };
    use std::future::Future;

    const URI: &str = "file:///source.ts";

    fn item() -> Value {
        json!({
            "name":"probe","kind":12,"detail":"source.ts","tags":[1],"uri":URI,
            "range":range(0),"selectionRange":range(2),"data":{"handle":[1,"owner"]}
        })
    }

    fn connect(supported: bool) -> (Connection, FakeServer) {
        let (mut connection, server) = connection(Encoding::Utf16, false);
        Arc::make_mut(&mut connection.capabilities).call_hierarchy = supported;
        (connection, server)
    }

    async fn exchange<T, F: Future<Output = Result<T, Error>>>(
        method: &str,
        params: Value,
        reply: Value,
        request: impl FnOnce(Connection) -> F,
    ) -> Result<T, Error> {
        let (connection, mut server) = connect(true);
        let respond = async {
            let sent = server.receive().await.unwrap().unwrap();
            assert_eq!(sent["method"], method);
            assert_eq!(sent["params"], params);
            let mut reply = reply;
            reply["jsonrpc"] = json!("2.0");
            reply["id"] = sent["id"].clone();
            server.send(reply).await.unwrap();
        };
        let (result, ()) = futures::join!(request(connection), respond);
        result
    }

    async fn prepare_answer(result: Value) -> Result<Vec<Item>, Error> {
        exchange(
            "textDocument/prepareCallHierarchy",
            json!({"textDocument":{"uri":URI},"position":position()}),
            json!({"result":result}),
            |connection| prepare(connection, URI.into(), position()),
        )
        .await
    }

    #[test]
    fn prepare_accepts_null() {
        run(async { assert!(prepare_answer(Value::Null).await.unwrap().is_empty()) });
    }

    #[test]
    fn prepare_accepts_one_object() {
        run(async {
            let raw = item();
            let results = prepare_answer(raw.clone()).await.unwrap();
            let [item] = results.as_slice() else {
                panic!("expected one item: {results:?}")
            };
            assert_eq!(item.name, "probe");
            assert_eq!(item.kind, 12);
            assert_eq!(item.detail.as_deref(), Some("source.ts"));
            assert_eq!(item.uri, URI);
            assert!(item.deprecated);
            assert_eq!(json!(item.range), range(0));
            assert_eq!(json!(item.selection_range), range(2));
            assert_eq!(*item.raw, raw);
        });
    }

    #[test]
    fn prepare_accepts_an_array_in_server_order() {
        run(async {
            let first = item();
            let mut second = item();
            second["name"] = json!("other");
            let results = prepare_answer(json!([first, second])).await.unwrap();
            assert_eq!(
                results
                    .iter()
                    .map(|item| item.name.as_str())
                    .collect::<Vec<_>>(),
                ["probe", "other"]
            );
        });
    }

    #[test]
    fn requests_without_the_capability_send_nothing() {
        run(async {
            let (connection, mut server) = connect(false);
            let raw = item();
            assert!(matches!(
                prepare(connection.clone(), URI.into(), position()).await,
                Err(Error::Unsupported)
            ));
            assert!(matches!(
                incoming(connection.clone(), &raw).await,
                Err(Error::Unsupported)
            ));
            assert!(matches!(
                outgoing(connection, &raw).await,
                Err(Error::Unsupported)
            ));
            assert!(server.receive().await.unwrap().is_none());
        });
    }

    #[test]
    fn incoming_sends_the_raw_item_including_data() {
        run(async {
            let raw = item();
            let results = exchange(
                "callHierarchy/incomingCalls",
                json!({"item":raw}),
                json!({"result":[{"from":raw,"fromRanges":[range(4)]}]}),
                |connection| incoming(connection, &raw),
            )
            .await
            .unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(*results[0].from.raw, raw);
            assert_eq!(json!(results[0].from_ranges), json!([range(4)]));
        });
    }

    #[test]
    fn outgoing_keeps_from_ranges() {
        run(async {
            let raw = item();
            let results = exchange(
                "callHierarchy/outgoingCalls",
                json!({"item":raw}),
                json!({"result":[{"to":raw,"fromRanges":[range(5),range(8)]}]}),
                |connection| outgoing(connection, &raw),
            )
            .await
            .unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(*results[0].to.raw, raw);
            assert_eq!(json!(results[0].from_ranges), json!([range(5), range(8)]));
        });
    }

    #[test]
    fn a_remote_error_surfaces_unchanged() {
        run(async {
            let raw = item();
            let response = ResponseError {
                code: -32603,
                message: "unavailable".into(),
                data: Some(json!({"reason":"server"})),
            };
            let result = exchange(
                "callHierarchy/outgoingCalls",
                json!({"item":raw}),
                json!({"error":response}),
                |connection| outgoing(connection, &raw),
            )
            .await;
            assert!(matches!(result, Err(Error::Remote(error)) if error == response));
        });
    }

    #[test]
    fn a_malformed_item_is_a_protocol_error() {
        run(async {
            let mut invalid = item();
            invalid.as_object_mut().unwrap().remove("selectionRange");
            assert!(matches!(
                prepare_answer(invalid).await,
                Err(Error::Protocol(_))
            ));
        });
    }
}
