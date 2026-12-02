//! Project-wide references with declarations excluded from the request.
use crate::{
    definition::{self, Location},
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range, uri_to_key},
};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use tempest_project::DocumentKey;

pub const REFERENCE_LIMIT: usize = 20_000;

#[derive(Debug, Eq, PartialEq)]
pub struct Reference {
    pub key: DocumentKey,
    pub range: Range,
}

pub async fn request(
    connection: Connection,
    uri: String,
    position: Position,
) -> Result<Vec<Reference>, Error> {
    if !connection.capabilities.references {
        return Err(Error::Unsupported);
    }
    let locations = definition::normalize(
        connection
            .router
            .request(
                "textDocument/references",
                json!({
                    "textDocument":{"uri":uri},
                    "position":position,
                    "context":{"includeDeclaration":false}
                }),
            )
            .await?,
    )?;
    Ok(bounded_unique(locations.iter()))
}

fn bounded_unique<'a>(locations: impl Iterator<Item = &'a Location>) -> Vec<Reference> {
    let mut keys = HashMap::new();
    let mut seen = HashSet::new();
    locations
        .filter_map(|location| {
            let key = keys
                .entry(location.uri.as_str())
                .or_insert_with(|| uri_to_key(&location.uri).ok())
                .as_ref()?;
            seen.insert(location).then(|| Reference {
                key: key.clone(),
                range: location.range,
            })
        })
        // Keep one extra distinct location so the caller can flag truncation.
        .take(REFERENCE_LIMIT + 1)
        .collect()
}

/// Ask tsserver which project actually contains an open document.
pub async fn configured_typescript_project(
    connection: Connection,
    uri: String,
) -> Result<bool, Error> {
    const COMMAND: &str = "typescript.tsserverRequest";
    if !connection
        .capabilities
        .execute_commands
        .iter()
        .any(|command| command == COMMAND)
    {
        return Err(Error::Unsupported);
    }
    let response = connection
        .router
        .request(
            "workspace/executeCommand",
            json!({"command": COMMAND, "arguments": ["projectInfo", {
                "file": uri,
                "needFileNameList": false,
            }]}),
        )
        .await?;
    if response["type"] != "response" || response["success"] != true {
        return Err(Error::Protocol(
            "Invalid TypeScript project info response".into(),
        ));
    }
    let name = response["body"]["configFileName"]
        .as_str()
        .ok_or_else(|| Error::Protocol("TypeScript did not identify the project".into()))?;
    let path = std::path::Path::new(name);
    Ok(path.is_absolute() && path.extension().is_some_and(|ext| ext == "json"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{connection, position, range, run},
    };
    use serde_json::Value;
    use std::{sync::Arc, time::Duration};

    const URI: &str = "file:///source.ts";

    fn enable_references(connection: &mut Connection) {
        Arc::make_mut(&mut connection.capabilities).references = true;
    }

    async fn answer(response: Value) -> Result<Vec<Reference>, Error> {
        let (mut connection, mut peer) = connection(Encoding::Utf16, true);
        enable_references(&mut connection);
        let task = tokio::spawn(request(connection, URI.into(), position()));
        let message = peer.receive().await.unwrap().unwrap();
        assert_eq!(message["method"], "textDocument/references");
        assert_eq!(
            message["params"],
            json!({
                "textDocument":{"uri":URI},
                "position":{"line":5,"character":2},
                "context":{"includeDeclaration":false}
            })
        );
        peer.send(json!({"jsonrpc":"2.0","id":message["id"],"result":response}))
            .await
            .unwrap();
        task.await.unwrap()
    }

    #[test]
    fn references_sends_the_position_with_include_declaration_false() {
        run(async {
            assert!(answer(json!([])).await.unwrap().is_empty());
        });
    }

    #[test]
    fn a_location_array_keeps_full_ranges_in_server_order() {
        run(async {
            let temp = tempfile::tempdir().unwrap();
            let z = file_uri(&temp, "z.ts");
            let a = file_uri(&temp, "a.ts");
            let response = json!([
                {"uri":z,"range":{"start":{"line":1,"character":6},"end":{"line":3,"character":2}}},
                {"uri":a,"range":range(2)}
            ]);
            let actual = answer(response.clone()).await.unwrap();
            assert_eq!(actual, expected(response));
        });
    }

    #[test]
    fn null_and_empty_answers_are_no_usages() {
        run(async {
            for response in [Value::Null, json!([])] {
                assert!(answer(response).await.unwrap().is_empty());
            }
        });
    }

    #[test]
    fn duplicate_locations_are_removed_in_server_order() {
        run(async {
            let temp = tempfile::tempdir().unwrap();
            let a_uri = file_uri(&temp, "a.ts");
            let b_uri = file_uri(&temp, "b.ts");
            let a = json!({"uri":a_uri,"range":range(2)});
            let b = json!({"uri":b_uri,"range":range(2)});
            let c = json!({"uri":a_uri,"range":range(3)});
            let actual = answer(json!([b, a, b, c, a])).await.unwrap();
            assert_eq!(actual, expected(json!([b, a, c])));
        });
    }

    #[test]
    fn a_large_duplicate_answer_keeps_only_the_bounded_prefix_of_unique_locations() {
        run(async {
            let temp = tempfile::tempdir().unwrap();
            let uri = file_uri(&temp, "a.ts");
            let response = (0..25_000)
                .flat_map(|line| {
                    let location = json!({"uri":uri,"range":range(line)});
                    [location.clone(), location]
                })
                .collect::<Vec<_>>();
            let actual = answer(json!(response)).await.unwrap();
            // The caller uses the extra distinct location to detect truncation.
            assert_eq!(actual.len(), REFERENCE_LIMIT + 1);
            for (column, location) in actual.iter().enumerate() {
                assert_eq!(location.range.start.character, column);
            }
        });
    }

    #[test]
    fn deduplication_stops_examining_locations_once_the_limit_is_known() {
        let temp = tempfile::tempdir().unwrap();
        let uri = file_uri(&temp, "a.ts");
        let locations = (0..25_000)
            .map(|column| Location {
                uri: uri.clone(),
                range: serde_json::from_value(range(column)).unwrap(),
            })
            .collect::<Vec<_>>();
        let mut visited = 0;
        let candidates = locations.iter().flat_map(|location| [location, location]);
        let actual = bounded_unique(candidates.inspect(|_| visited += 1));
        assert_eq!(actual.len(), REFERENCE_LIMIT + 1);
        assert_eq!(visited, 2 * REFERENCE_LIMIT + 1);
    }

    fn file_uri(temp: &tempfile::TempDir, name: &str) -> String {
        let path = temp.path().join(name);
        std::fs::File::create(&path).unwrap();
        crate::sync::path_to_uri(path).unwrap()
    }

    fn expected(response: Value) -> Vec<Reference> {
        serde_json::from_value::<Vec<Location>>(response)
            .unwrap()
            .into_iter()
            .map(|location| Reference {
                key: uri_to_key(&location.uri).unwrap(),
                range: location.range,
            })
            .collect()
    }

    #[test]
    fn an_absent_capability_sends_nothing_and_returns_unsupported() {
        run(async {
            let (connection, mut peer) = connection(Encoding::Utf16, true);
            let task = tokio::spawn(request(connection.clone(), URI.into(), position()));
            assert!(
                tokio::time::timeout(Duration::from_millis(20), peer.receive())
                    .await
                    .is_err()
            );
            assert_eq!(task.await.unwrap(), Err(Error::Unsupported));
        });
    }

    #[test]
    fn a_malformed_answer_is_a_protocol_error() {
        run(async {
            for response in [json!(false), json!({}), json!([{"range":{}}])] {
                assert!(matches!(answer(response).await, Err(Error::Protocol(_))));
            }
        });
    }

    #[test]
    fn dropping_a_pending_request_sends_cancel_request() {
        run(async {
            let (mut connection, mut peer) = connection(Encoding::Utf16, true);
            enable_references(&mut connection);
            let task = tokio::spawn(request(connection.clone(), URI.into(), position()));
            let message = peer.receive().await.unwrap().unwrap();
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
            let cancel = peer.receive().await.unwrap().unwrap();
            assert_eq!(cancel["method"], "$/cancelRequest");
            assert_eq!(cancel["params"]["id"], message["id"]);
        });
    }
}

pub(crate) fn from_locations(locations: &[Location]) -> Vec<Reference> {
    bounded_unique(locations.iter())
}
