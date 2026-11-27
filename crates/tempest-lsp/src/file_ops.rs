//! Requests for edits before a filesystem rename or move.
use crate::{
    lifecycle::Connection, rename::edit_or_null, rpc::Error, workspace_edit::WorkspaceEdit,
};
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileRename {
    pub old_uri: String,
    pub new_uri: String,
}

pub async fn will_rename_files(
    connection: Connection,
    files: &[FileRename],
) -> Result<Option<WorkspaceEdit>, Error> {
    let result = connection
        .router
        .request("workspace/willRenameFiles", json!({"files":files}))
        .await?;
    edit_or_null(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rpc::exchange,
        test_support::Step::{Expect, Send},
        workspace_edit::Operation,
    };
    use serde_json::json;

    #[test]
    fn will_rename_sends_paired_uris_and_reads_import_edits_or_null() {
        let files = [
            FileRename {
                old_uri: "file:///a.ts".into(),
                new_uri: "file:///b.ts".into(),
            },
            FileRename {
                old_uri: "file:///old".into(),
                new_uri: "file:///new".into(),
            },
        ];
        let request = |id| {
            Expect(
                json!({"jsonrpc":"2.0","id":id,"method":"workspace/willRenameFiles","params":{"files":[
                    {"oldUri":"file:///a.ts","newUri":"file:///b.ts"},
                    {"oldUri":"file:///old","newUri":"file:///new"}
                ]}}),
            )
        };
        exchange(
            vec![
                request(1),
                Send(
                    json!({"jsonrpc":"2.0","id":1,"result":{"changes":{"file:///importer.ts":[
                        {"range":{"start":{"line":0,"character":15},"end":{"line":0,"character":19}},"newText":"./b.js"}
                    ]}}}),
                ),
                request(2),
                Send(json!({"jsonrpc":"2.0","id":2,"result":null})),
            ],
            async move |connection| {
                let edit = will_rename_files(connection.clone(), &files)
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    matches!(&edit.operations[..], [Operation::Edit { uri, version: None, edits }]
                if uri == "file:///importer.ts" && edits[0].new_text == "./b.js")
                );
                assert_eq!(will_rename_files(connection, &files).await.unwrap(), None);
            },
        );
    }
}
