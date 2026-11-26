use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub struct Location {
    pub uri: String,
    pub range: Range,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocationLink {
    target_uri: String,
    target_selection_range: Range,
}
pub fn normalize(result: Value) -> Result<Vec<Location>, Error> {
    let values = match result {
        Value::Null => return Ok(Vec::new()),
        Value::Array(values) => values,
        value => vec![value],
    };
    values
        .into_iter()
        .map(|value| {
            let result = if value.get("targetUri").is_some() {
                serde_json::from_value::<LocationLink>(value).map(|link| Location {
                    uri: link.target_uri,
                    range: link.target_selection_range,
                })
            } else {
                serde_json::from_value::<Location>(value)
            };
            result.map_err(|error| Error::Protocol(error.to_string()))
        })
        .collect()
}
/// Owns the connection snapshot, so the caller may spawn it without borrowing
/// the document-sync actor while a server takes arbitrarily long to reply.
pub async fn request(
    connection: Connection,
    uri: String,
    position: Position,
) -> Result<Vec<Location>, Error> {
    normalize(
        connection
            .router
            .request(
                "textDocument/definition",
                json!({"textDocument":{"uri":uri},"position":position}),
            )
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lifecycle::Encoding, rpc::Router, test_support::FakeServer};
    use std::time::Duration;
    fn range(character: usize) -> Value {
        json!({"start":{"line":1,"character":character},"end":{"line":1,"character":character+2}})
    }
    #[test]
    fn definition_accepts_all_three_shapes() {
        tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
            tokio::time::timeout(Duration::from_secs(3),async {
                let location=json!({"uri":"file:///a.ts","range":range(2)});
                let link=json!({"targetUri":"file:///a.ts","targetRange":range(0),"targetSelectionRange":range(2),"originSelectionRange":range(5)});
                for response in [location.clone(),json!([location.clone(),location.clone()]),json!([link.clone()])] {
                    let(client,mut peer)=FakeServer::pair();let(r,w)=tokio::io::split(client);let(router,_)=Router::start(r,w,None);
                    let task=tokio::spawn(request(Connection {router,capabilities:std::sync::Arc::default(),encoding:Encoding::Utf16,generation:1,process_id:0},"file:///source.ts".into(),Position {line:5,character:2}));
                    let msg=peer.receive().await.unwrap().unwrap();
                    assert_eq!(msg["method"],"textDocument/definition");assert_eq!(msg["params"],json!({"textDocument":{"uri":"file:///source.ts"},"position":{"line":5,"character":2}}));
                    peer.send(json!({"jsonrpc":"2.0","id":msg["id"],"result":response})).await.unwrap();
                    let actual=task.await.unwrap().unwrap();let expected:Location=serde_json::from_value(location.clone()).unwrap();
                    assert_eq!(actual.len(),if response.as_array().is_some_and(|a|a.len()==2) {2} else {1});
                    assert!(actual.iter().all(|target|target==&expected));
                }
            }).await.expect("definition test timed out");
        });
    }
    #[test]
    fn definition_null_is_empty_list() {
        assert_eq!(normalize(Value::Null).unwrap(), []);
        assert_eq!(normalize(json!([])).unwrap(), []);
        assert!(normalize(json!({"unexpected":true})).is_err());
    }
}
