use crate::{lifecycle::ServerId, sync::Range};
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Deserialize, serde::Serialize)]
pub struct Diagnostic {
    pub range: Range,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub severity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Batch {
    pub server: ServerId,
    pub uri: String,
    pub version: Option<i32>,
    pub diagnostics: Vec<Diagnostic>,
}
#[derive(Deserialize)]
struct Params {
    uri: String,
    version: Option<i32>,
    diagnostics: Vec<Diagnostic>,
}
pub(crate) fn parse(server: ServerId, params: Value) -> Result<Batch, serde_json::Error> {
    let params: Params = serde_json::from_value(params)?;
    Ok(Batch {
        server,
        uri: params.uri,
        version: params.version,
        diagnostics: params.diagnostics,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::{Event, notification_event},
        rpc::{self, Router},
        test_support::FakeServer,
    };
    use serde_json::json;
    use std::{future::Future, time::Duration};
    use tokio::sync::mpsc;
    fn run(future: impl Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(3), future)
                    .await
                    .expect("diagnostics test timed out");
            });
    }
    async fn receive(events: &mut mpsc::UnboundedReceiver<rpc::Event>, server: ServerId) -> Batch {
        let rpc::Event::Notification { method, params } = events.recv().await.unwrap() else {
            panic!("expected notification");
        };
        let Event::Diagnostics(batch) = notification_event(server, method, params) else {
            panic!("expected diagnostics event");
        };
        batch
    }
    fn diagnostic() -> Value {
        json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},"severity":1,"code":2322,"source":"typescript","message":"Type mismatch"})
    }
    #[test]
    fn publish_diagnostics_event_carries_server_id_and_version() {
        run(async {
            let (client, mut peer) = FakeServer::pair();
            let (r, w) = tokio::io::split(client);
            let (_router, mut events) = Router::start(r, w, None);
            peer.send(json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///ti%E1%BA%BFng.ts","version":7,"diagnostics":[diagnostic()]}})).await.unwrap();
            let batch = receive(&mut events, ServerId(17)).await;
            assert_eq!(batch.server, ServerId(17));
            assert_eq!(batch.version, Some(7));
            assert_eq!(batch.uri, "file:///ti%E1%BA%BFng.ts");
            assert_eq!(
                batch.diagnostics,
                vec![serde_json::from_value::<Diagnostic>(diagnostic()).unwrap()]
            );
        });
    }
    #[test]
    fn empty_diagnostics_clears_previous() {
        run(async {
            let (client, mut peer) = FakeServer::pair();
            let (r, w) = tokio::io::split(client);
            let (_router, mut events) = Router::start(r, w, None);
            for diagnostics in [json!([diagnostic()]), json!([])] {
                peer.send(json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":"file:///a.ts","diagnostics":diagnostics}})).await.unwrap();
                let batch = receive(&mut events, ServerId(3)).await;
                assert_eq!(batch.server, ServerId(3));
                assert_eq!(batch.version, None);
                assert_eq!(batch.uri, "file:///a.ts");
                assert_eq!(
                    batch.diagnostics.len(),
                    diagnostics.as_array().unwrap().len()
                );
            }
        });
    }
}
