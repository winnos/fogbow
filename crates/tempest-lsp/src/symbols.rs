//! Hierarchical document symbols and ordered workspace results.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentSymbol {
    pub name: String,
    pub detail: Option<String>,
    pub kind: u32,
    pub deprecated: bool,
    pub range: Range,
    pub selection_range: Range,
    pub children: Vec<DocumentSymbol>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceSymbol {
    pub name: String,
    pub kind: u32,
    pub container: Option<String>,
    pub uri: String,
    pub range: Range,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    name: String,
    detail: Option<String>,
    kind: u32,
    deprecated: Option<bool>,
    #[serde(default)]
    tags: Vec<u32>,
    range: Range,
    selection_range: Range,
    #[serde(default)]
    children: Vec<Node>,
}
impl From<Node> for DocumentSymbol {
    fn from(node: Node) -> Self {
        Self {
            name: node.name,
            detail: node.detail,
            kind: node.kind,
            deprecated: node.deprecated == Some(true) || node.tags.contains(&1),
            range: node.range,
            selection_range: node.selection_range,
            children: node.children.into_iter().map(Self::from).collect(),
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Information {
    name: String,
    kind: u32,
    container_name: Option<String>,
    deprecated: Option<bool>,
    #[serde(default)]
    tags: Vec<u32>,
    location: crate::definition::Location,
}
fn array(value: Value) -> Result<Vec<Value>, Error> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(values) => Ok(values),
        value => serde_json::from_value(value).map_err(|e| Error::Protocol(e.to_string())),
    }
}
pub async fn document(connection: Connection, uri: String) -> Result<Vec<DocumentSymbol>, Error> {
    if !connection.capabilities.document_symbol {
        return Err(Error::Unsupported);
    }
    let values = array(
        connection
            .router
            .request(
                "textDocument/documentSymbol",
                json!({"textDocument":{"uri":uri}}),
            )
            .await?,
    )?;
    let flat = values
        .first()
        .is_some_and(|value| value.get("location").is_some());
    let mut symbols = values
        .into_iter()
        .map(|value| {
            if flat {
                let info: Information =
                    serde_json::from_value(value).map_err(|e| Error::Protocol(e.to_string()))?;
                Ok(DocumentSymbol {
                    name: info.name,
                    detail: info.container_name,
                    kind: info.kind,
                    deprecated: info.deprecated == Some(true) || info.tags.contains(&1),
                    range: info.location.range,
                    selection_range: info.location.range,
                    children: Vec::new(),
                })
            } else {
                serde_json::from_value::<Node>(value)
                    .map(DocumentSymbol::from)
                    .map_err(|e| Error::Protocol(e.to_string()))
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if flat {
        symbols.sort_by_key(|symbol| (symbol.range.start.line, symbol.range.start.character));
    }
    Ok(symbols)
}
pub async fn workspace(
    connection: Connection,
    query: String,
) -> Result<Vec<WorkspaceSymbol>, Error> {
    if !connection.capabilities.workspace_symbol {
        return Err(Error::Unsupported);
    }
    #[derive(Deserialize)]
    struct Location {
        uri: String,
        range: Option<Range>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Wire {
        name: String,
        kind: u32,
        container_name: Option<String>,
        location: Location,
    }
    let values = array(
        connection
            .router
            .request("workspace/symbol", json!({"query":query}))
            .await?,
    )?;
    values
        .into_iter()
        .map(|value| {
            let wire: Wire =
                serde_json::from_value(value).map_err(|e| Error::Protocol(e.to_string()))?;
            let start = Position {
                line: 0,
                character: 0,
            };
            Ok(WorkspaceSymbol {
                name: wire.name,
                kind: wire.kind,
                container: wire.container_name,
                uri: wire.location.uri,
                range: wire.location.range.unwrap_or(Range { start, end: start }),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{answer, range, run},
    };

    #[test]
    fn symbol_payload_array_reuses_its_existing_allocation() {
        let payload = json!([{"name":"symbol", "children":[{"name":"child"}]}]);
        let allocation = payload.as_array().unwrap().as_ptr();
        let symbols = array(payload).unwrap();
        assert_eq!(
            symbols.as_ptr(),
            allocation,
            "an already parsed array must not be rebuilt"
        );
        assert_eq!(symbols[0]["children"][0]["name"], "child");
    }
    #[test]
    fn document_symbols_accept_the_hierarchical_and_the_flat_shape() {
        run(async {
            let child = json!({"name":"child","kind":6,"range":range(2),"selectionRange":range(3),"deprecated":true});
            let node = json!({"name":"Parent","detail":"detail","kind":5,"range":range(0),"selectionRange":range(1),"tags":[1],"children":[child]});
            let actual = answer(
                Encoding::Utf16,
                json!([node]),
                "textDocument/documentSymbol",
                json!({"textDocument":{"uri":"file:///source.ts"}}),
                |connection| document(connection, "file:///source.ts".into()),
            )
            .await
            .unwrap();
            assert_eq!(
                actual,
                vec![DocumentSymbol {
                    name: "Parent".into(),
                    detail: Some("detail".into()),
                    kind: 5,
                    deprecated: true,
                    range: serde_json::from_value(range(0)).unwrap(),
                    selection_range: serde_json::from_value(range(1)).unwrap(),
                    children: vec![DocumentSymbol {
                        name: "child".into(),
                        detail: None,
                        kind: 6,
                        deprecated: true,
                        range: serde_json::from_value(range(2)).unwrap(),
                        selection_range: serde_json::from_value(range(3)).unwrap(),
                        children: Vec::new()
                    }],
                }]
            );
            let flat = json!([
                {"name":"last","kind":12,"containerName":"Parent","deprecated":true,"location":{"uri":"file:///source.ts","range":range(8)}},
                {"name":"first","kind":13,"tags":[1],"location":{"uri":"file:///source.ts","range":range(1)}},
                {"name":"middle","kind":14,"location":{"uri":"file:///source.ts","range":range(4)}}
            ]);
            let actual = answer(
                Encoding::Utf16,
                flat,
                "textDocument/documentSymbol",
                json!({"textDocument":{"uri":"file:///source.ts"}}),
                |connection| document(connection, "file:///source.ts".into()),
            )
            .await
            .unwrap();
            assert_eq!(
                actual
                    .iter()
                    .map(|symbol| symbol.name.as_str())
                    .collect::<Vec<_>>(),
                ["first", "middle", "last"]
            );
            assert_eq!(
                actual
                    .iter()
                    .map(|symbol| symbol.deprecated)
                    .collect::<Vec<_>>(),
                [true, false, true]
            );
            assert_eq!(actual[2].detail.as_deref(), Some("Parent"));
            assert!(
                actual
                    .iter()
                    .all(|symbol| symbol.children.is_empty()
                        && symbol.range == symbol.selection_range)
            );
            for response in [Value::Null, json!([])] {
                assert!(
                    answer(
                        Encoding::Utf16,
                        response,
                        "textDocument/documentSymbol",
                        json!({"textDocument":{"uri":"file:///source.ts"}}),
                        |connection| document(connection, "file:///source.ts".into())
                    )
                    .await
                    .unwrap()
                    .is_empty()
                );
            }
        });
    }
    #[test]
    fn workspace_symbol_without_a_range_reads_as_the_file_start() {
        run(async {
            let actual = answer(Encoding::Utf16, json!([
                {"name":"later","kind":12,"containerName":"Module","location":{"uri":"file:///b.ts","range":range(8)}},
                {"name":"unresolved","kind":5,"location":{"uri":"file:///a.ts"}}
            ]), "workspace/symbol", json!({"query":"ế"}), |connection| workspace(connection, "ế".into())).await.unwrap();
            let start = Position {
                line: 0,
                character: 0,
            };
            assert_eq!(
                actual,
                vec![
                    WorkspaceSymbol {
                        name: "later".into(),
                        kind: 12,
                        container: Some("Module".into()),
                        uri: "file:///b.ts".into(),
                        range: serde_json::from_value(range(8)).unwrap()
                    },
                    WorkspaceSymbol {
                        name: "unresolved".into(),
                        kind: 5,
                        container: None,
                        uri: "file:///a.ts".into(),
                        range: Range { start, end: start }
                    },
                ]
            );
            for response in [Value::Null, json!([])] {
                assert!(
                    answer(
                        Encoding::Utf16,
                        response,
                        "workspace/symbol",
                        json!({"query":""}),
                        |connection| workspace(connection, "".into())
                    )
                    .await
                    .unwrap()
                    .is_empty()
                );
            }
        });
    }
}
