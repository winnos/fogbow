//! Document and selection formatting over LSP.
use crate::{lifecycle::Connection, rpc::Error, sync::Range, workspace_edit::TextEdit};
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormattingOptions {
    pub tab_size: usize,
    pub insert_spaces: bool,
    // TypeScript accepts indentSize separately from the width of a tab.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indent_size: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trim_trailing_whitespace: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub insert_final_newline: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trim_final_newlines: Option<bool>,
}

pub async fn request(
    connection: Connection,
    uri: &str,
    range: Option<Range>,
    options: FormattingOptions,
) -> Result<Vec<TextEdit>, Error> {
    let (method, params) = match range {
        Some(range) => (
            "textDocument/rangeFormatting",
            json!({"textDocument":{"uri":uri},"range":range,"options":options}),
        ),
        None => (
            "textDocument/formatting",
            json!({"textDocument":{"uri":uri},"options":options}),
        ),
    };
    let answer = connection.router.request(method, params).await?;
    serde_json::from_value::<Option<Vec<TextEdit>>>(answer)
        .map(Option::unwrap_or_default)
        .map_err(|error| Error::Protocol(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capabilities, lifecycle::Encoding, rpc::Router, sync::Position, test_support::FakeServer,
    };
    use serde_json::Value;
    use std::time::Duration;

    const URI: &str = "file:///a.ts";

    #[test]
    fn formatting_request_carries_the_editorconfig_options() {
        let (sent, edits) = exchange(None, json!([{"range":selection(),"newText":" "}]));
        assert_eq!(sent["method"], "textDocument/formatting");
        assert_eq!(
            sent["params"],
            json!({"textDocument":{"uri":URI},"options":{
                "tabSize":4,"indentSize":2,"insertSpaces":false,"trimTrailingWhitespace":true,
                "insertFinalNewline":false,"trimFinalNewlines":true
            }})
        );
        assert_eq!(edits[0].range, selection());
        assert_eq!(edits[0].new_text, " ");
    }

    #[test]
    fn range_formatting_request_carries_the_selection_range() {
        let (sent, _) = exchange(Some(selection()), json!([]));
        assert_eq!(sent["method"], "textDocument/rangeFormatting");
        assert_eq!(sent["params"]["range"], json!(selection()));
    }

    #[test]
    fn a_null_formatting_result_means_no_edits() {
        let (_, edits) = exchange(None, Value::Null);
        assert!(edits.is_empty());
    }

    #[test]
    fn client_advertises_formatting_and_server_providers_are_parsed() {
        let client = capabilities::client();
        assert_eq!(client["textDocument"]["formatting"], json!({}));
        assert_eq!(client["textDocument"]["rangeFormatting"], json!({}));
        let caps = capabilities::ServerCapabilities::parse(&json!({
            "documentFormattingProvider":true,"documentRangeFormattingProvider":{}
        }));
        assert!(caps.formatting && caps.range_formatting);
        let caps = capabilities::ServerCapabilities::parse(&json!({
            "documentFormattingProvider":false
        }));
        assert!(!caps.formatting && !caps.range_formatting);
    }

    fn selection() -> Range {
        Range {
            start: Position {
                line: 1,
                character: 3,
            },
            end: Position {
                line: 2,
                character: 5,
            },
        }
    }

    fn exchange(range: Option<Range>, result: Value) -> (Value, Vec<TextEdit>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(3), async {
                    let (client, mut server) = FakeServer::pair();
                    let (reader, writer) = tokio::io::split(client);
                    let (router, _) = Router::start(reader, writer, None);
                    let connection = Connection {
                        router,
                        capabilities: std::sync::Arc::default(),
                        encoding: Encoding::Utf16,
                        generation: 1,
                        process_id: 0,
                    };
                    let options = FormattingOptions {
                        tab_size: 4,
                        indent_size: Some(2),
                        insert_spaces: false,
                        trim_trailing_whitespace: Some(true),
                        insert_final_newline: Some(false),
                        trim_final_newlines: Some(true),
                    };
                    let task = tokio::spawn(request(connection, URI, range, options));
                    let sent = server.receive().await.unwrap().unwrap();
                    server
                        .send(json!({"jsonrpc":"2.0","id":sent["id"],"result":result}))
                        .await
                        .unwrap();
                    (sent, task.await.unwrap().unwrap())
                })
                .await
                .expect("formatting exchange timed out")
            })
    }
}
