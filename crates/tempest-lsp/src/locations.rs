//! Navigation requests sharing definition's location normalization.
use crate::{
    definition::{self, Location},
    lifecycle::Connection,
    rpc::Error,
    sync::Position,
};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    TypeDefinition,
    Implementation,
}
pub async fn request(
    connection: Connection,
    kind: Kind,
    uri: String,
    position: Position,
) -> Result<Vec<Location>, Error> {
    let (supported, method) = match kind {
        Kind::TypeDefinition => (
            connection.capabilities.type_definition,
            "textDocument/typeDefinition",
        ),
        Kind::Implementation => (
            connection.capabilities.implementation,
            "textDocument/implementation",
        ),
    };
    if !supported {
        return Err(Error::Unsupported);
    }
    let locations = definition::normalize(
        connection
            .router
            .request(
                method,
                json!({"textDocument":{"uri":uri},"position":position}),
            )
            .await?,
    )?;
    let mut unique = Vec::with_capacity(locations.len());
    for location in locations {
        if !unique.contains(&location) {
            unique.push(location);
        }
    }
    Ok(unique)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        capabilities::ServerCapabilities, lifecycle::Encoding, rpc::Router,
        test_support::FakeServer,
    };
    use serde_json::Value;
    use std::{future::Future, sync::Arc, time::Duration};

    pub(crate) fn run(future: impl Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(3), future)
                    .await
                    .expect("request test timed out");
            });
    }
    pub(crate) fn connection(encoding: Encoding, supported: bool) -> (Connection, FakeServer) {
        let (client, peer) = FakeServer::pair();
        let (reader, writer) = tokio::io::split(client);
        let (router, _) = Router::start(reader, writer, None);
        let capabilities = if supported {
            ServerCapabilities::parse(&json!({"hoverProvider":true,"typeDefinitionProvider":true,
                "implementationProvider":true,"signatureHelpProvider":{},"documentHighlightProvider":true,
                "documentSymbolProvider":true,"workspaceSymbolProvider":true}))
        } else {
            ServerCapabilities::default()
        };
        (
            Connection {
                router,
                encoding,
                capabilities: Arc::new(capabilities),
                generation: 1,
                process_id: 0,
            },
            peer,
        )
    }
    pub(crate) fn position() -> Position {
        Position {
            line: 5,
            character: 2,
        }
    }
    pub(crate) fn params() -> Value {
        json!({"textDocument":{"uri":"file:///source.ts"},"position":position()})
    }
    pub(crate) fn range(character: usize) -> Value {
        json!({"start":{"line":1,"character":character},"end":{"line":1,"character":character+2}})
    }
    pub(crate) async fn answer<
        T: Send + 'static,
        F: Future<Output = Result<T, Error>> + Send + 'static,
    >(
        encoding: Encoding,
        response: Value,
        method: &str,
        params: Value,
        request: impl FnOnce(Connection) -> F,
    ) -> Result<T, Error> {
        let (connection, mut peer) = connection(encoding, true);
        let task = tokio::spawn(request(connection));
        let message = peer.receive().await.unwrap().unwrap();
        assert_eq!(message["method"], method);
        assert_eq!(message["params"], params);
        peer.send(json!({"jsonrpc":"2.0","id":message["id"],"result":response}))
            .await
            .unwrap();
        task.await.unwrap()
    }
    async fn wrapper(index: usize, connection: Connection) -> Result<(), Error> {
        let uri = "file:///source.ts".to_owned();
        match index {
            0 => request(connection, Kind::TypeDefinition, uri, position())
                .await
                .map(|_| ()),
            1 => request(connection, Kind::Implementation, uri, position())
                .await
                .map(|_| ()),
            2 => crate::hover::request(connection, uri, position())
                .await
                .map(|_| ()),
            3 => crate::signature::request(
                connection,
                uri,
                position(),
                crate::signature::Trigger::Invoked,
                None,
            )
            .await
            .map(|_| ()),
            4 => crate::highlight::request(connection, uri, position())
                .await
                .map(|_| ()),
            5 => crate::symbols::document(connection, uri).await.map(|_| ()),
            6 => crate::symbols::workspace(connection, "query".into())
                .await
                .map(|_| ()),
            _ => unreachable!(),
        }
    }
    #[test]
    fn type_definition_and_implementation_send_their_methods_and_accept_all_three_shapes() {
        run(async {
            let location = json!({"uri":"file:///a.ts","range":range(2)});
            let link = json!({"targetUri":"file:///a.ts","targetRange":range(0),"targetSelectionRange":range(2)});
            for (kind, method) in [
                (Kind::TypeDefinition, "textDocument/typeDefinition"),
                (Kind::Implementation, "textDocument/implementation"),
            ] {
                for response in [
                    location.clone(),
                    json!([location.clone()]),
                    json!([link.clone()]),
                ] {
                    let actual = answer(
                        Encoding::Utf16,
                        response,
                        method,
                        params(),
                        move |connection| {
                            request(connection, kind, "file:///source.ts".into(), position())
                        },
                    )
                    .await
                    .unwrap();
                    assert_eq!(
                        actual,
                        vec![serde_json::from_value::<Location>(location.clone()).unwrap()]
                    );
                }
                for response in [Value::Null, json!([])] {
                    assert!(
                        answer(
                            Encoding::Utf16,
                            response,
                            method,
                            params(),
                            move |connection| request(
                                connection,
                                kind,
                                "file:///source.ts".into(),
                                position()
                            )
                        )
                        .await
                        .unwrap()
                        .is_empty()
                    );
                }
            }
        });
    }
    #[test]
    fn duplicate_locations_are_removed_in_server_order() {
        run(async {
            let a = json!({"uri":"file:///a.ts","range":range(2)});
            let b = json!({"uri":"file:///b.ts","range":range(2)});
            let c = json!({"uri":"file:///a.ts","range":range(3)});
            let link = json!({"targetUri":"file:///a.ts","targetRange":range(0),"targetSelectionRange":range(2)});
            let actual = answer(
                Encoding::Utf16,
                json!([b, a, c, link, b]),
                "textDocument/implementation",
                params(),
                |connection| {
                    request(
                        connection,
                        Kind::Implementation,
                        "file:///source.ts".into(),
                        position(),
                    )
                },
            )
            .await
            .unwrap();
            assert_eq!(
                actual,
                [b, a, c]
                    .into_iter()
                    .map(|value| serde_json::from_value::<Location>(value).unwrap())
                    .collect::<Vec<_>>()
            );
        });
    }
    #[test]
    fn an_absent_capability_sends_nothing_and_returns_unsupported() {
        run(async {
            for all_absent in [true, false] {
                for index in 0..7 {
                    let (mut connection, mut peer) = connection(Encoding::Utf16, !all_absent);
                    let capabilities = Arc::make_mut(&mut connection.capabilities);
                    match index {
                        0 => capabilities.type_definition = false,
                        1 => capabilities.implementation = false,
                        2 => capabilities.hover = false,
                        3 => capabilities.signature_help = None,
                        4 => capabilities.document_highlight = false,
                        5 => capabilities.document_symbol = false,
                        6 => capabilities.workspace_symbol = false,
                        _ => unreachable!(),
                    }
                    let task = tokio::spawn(wrapper(index, connection.clone()));
                    assert!(
                        tokio::time::timeout(Duration::from_millis(20), peer.receive())
                            .await
                            .is_err(),
                        "wrapper {index} sent a frame"
                    );
                    assert_eq!(
                        task.await.unwrap(),
                        Err(Error::Unsupported),
                        "wrapper {index}"
                    );
                }
            }
        });
    }
    #[test]
    fn a_malformed_answer_is_a_protocol_error_for_every_wrapper() {
        run(async {
            for index in 0..7 {
                for response in [json!(false), json!({}), json!([{"range":{}}])] {
                    let (connection, mut peer) = connection(Encoding::Utf16, true);
                    let task = tokio::spawn(wrapper(index, connection));
                    let message = peer.receive().await.unwrap().unwrap();
                    peer.send(json!({"jsonrpc":"2.0","id":message["id"],"result":response}))
                        .await
                        .unwrap();
                    assert!(
                        matches!(task.await.unwrap(), Err(Error::Protocol(_))),
                        "wrapper {index}"
                    );
                }
            }
        });
    }
    #[test]
    fn dropping_a_pending_wrapper_sends_cancel_request() {
        run(async {
            for index in 0..7 {
                let (connection, mut peer) = connection(Encoding::Utf16, true);
                let task = tokio::spawn(wrapper(index, connection.clone()));
                let message = peer.receive().await.unwrap().unwrap();
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
                let cancel = peer.receive().await.unwrap().unwrap();
                assert_eq!(cancel["method"], "$/cancelRequest");
                assert_eq!(cancel["params"]["id"], message["id"]);
            }
        });
    }
}
