//! Symbol rename protocol requests.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
    workspace_edit::{self, WorkspaceEdit},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum Prepared {
    Range(Range),
    Placeholder {
        range: Range,
        placeholder: String,
    },
    DefaultBehavior {
        #[serde(rename = "defaultBehavior")]
        default_behavior: bool,
    },
}

pub async fn prepare(
    connection: Connection,
    uri: &str,
    position: Position,
) -> Result<Option<Prepared>, Error> {
    let result = connection
        .router
        .request(
            "textDocument/prepareRename",
            json!({"textDocument":{"uri":uri},"position":position}),
        )
        .await?;
    serde_json::from_value(result).map_err(|error| Error::Protocol(error.to_string()))
}

pub async fn request(
    connection: Connection,
    uri: &str,
    position: Position,
    new_name: &str,
) -> Result<Option<WorkspaceEdit>, Error> {
    let result = connection
        .router
        .request(
            "textDocument/rename",
            json!({"textDocument":{"uri":uri},"position":position,"newName":new_name}),
        )
        .await?;
    edit_or_null(&result)
}

pub(crate) fn edit_or_null(value: &Value) -> Result<Option<WorkspaceEdit>, Error> {
    (!value.is_null())
        .then(|| workspace_edit::parse(value))
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rpc::{ResponseError, exchange},
        test_support::Step::{Expect, Send},
        workspace_edit::Operation,
    };

    const URI: &str = "file:///source.ts";
    const POSITION: Position = Position {
        line: 3,
        character: 9,
    };

    #[test]
    fn prepare_rename_preserves_supported_shapes_and_remote_errors() {
        let range = Range {
            start: POSITION,
            end: Position {
                line: 3,
                character: 13,
            },
        };
        let replies = [
            json!({"result":range}),
            json!({"result":{"range":range,"placeholder":"name"}}),
            json!({"result":{"defaultBehavior":true}}),
            json!({"result":null}),
            json!({"error":{"code":-32602,"message":"can't rename"}}),
        ];
        let steps = replies.into_iter().enumerate().flat_map(|(index, mut reply)| {
            let id = index + 1;
            reply["jsonrpc"] = json!("2.0");
            reply["id"] = json!(id);
            [
                Expect(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/prepareRename","params":{
                    "textDocument":{"uri":URI},"position":POSITION
                }})),
                Send(reply),
            ]
        }).collect();
        exchange(steps, async move |connection| {
            for expected in [
                Ok(Some(Prepared::Range(range))),
                Ok(Some(Prepared::Placeholder {
                    range,
                    placeholder: "name".into(),
                })),
                Ok(Some(Prepared::DefaultBehavior {
                    default_behavior: true,
                })),
                Ok(None),
                Err(Error::Remote(ResponseError {
                    code: -32602,
                    message: "can't rename".into(),
                    data: None,
                })),
            ] {
                assert_eq!(prepare(connection.clone(), URI, POSITION).await, expected);
            }
        });
    }

    #[test]
    fn rename_sends_the_new_name_and_returns_the_versioned_edit() {
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"textDocument/rename","params":{
                        "textDocument":{"uri":URI},"position":POSITION,"newName":"rating"
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":{"documentChanges":[
                    {"textDocument":{"uri":URI,"version":12},"edits":[]}
                ]}})),
            ],
            async move |connection| {
                let edit = request(connection, URI, POSITION, "rating")
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    edit.operations,
                    [Operation::Edit {
                        uri: URI.into(),
                        version: Some(12),
                        edits: vec![]
                    }]
                );
            },
        );
    }
}
