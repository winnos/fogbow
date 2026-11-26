//! Workspace commands and the single supported tsserver request.
use crate::{lifecycle::Connection, rpc::Error};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Command {
    pub title: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<Value>>,
}

pub async fn execute(connection: Connection, command: &Command) -> Result<Value, Error> {
    // The tsserver escape hatch is callable only through get_edits_for_refactor.
    if command.command == "typescript.tsserverRequest" {
        return Err(Error::Unsupported);
    }
    let mut params = json!({"command":command.command});
    if let Some(arguments) = &command.arguments {
        params["arguments"] = json!(arguments);
    }
    connection
        .router
        .request("workspace/executeCommand", params)
        .await
}

/// An opaque, validated getEditsForRefactor argument. Preserve the server's entire object.
#[derive(Clone, Debug)]
pub struct RefactorArgs(Value);

impl RefactorArgs {
    pub fn parse(value: &Value) -> Result<Self, Error> {
        let text = |key| value[key].as_str().is_some_and(|text| !text.is_empty());
        let one_based = |key| value[key].as_u64().is_some_and(|number| number > 0);
        if !["file", "refactor", "action"].into_iter().all(text)
            || !one_based("startLine")
            || !one_based("startOffset")
            || (value.get("endLine").is_some() || value.get("endOffset").is_some())
                && !(one_based("endLine") && one_based("endOffset"))
        {
            return Err(Error::Protocol(
                "invalid getEditsForRefactor arguments".into(),
            ));
        }
        Ok(Self(value.clone()))
    }
}

pub async fn get_edits_for_refactor(
    connection: Connection,
    args: &RefactorArgs,
) -> Result<Value, Error> {
    connection.router.request(
        "workspace/executeCommand",
        json!({"command":"typescript.tsserverRequest","arguments":["getEditsForRefactor",args.0]}),
    ).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rpc::exchange,
        test_support::Step::{Expect, Send},
    };

    #[test]
    fn refactor_arguments_are_verbatim_and_the_response_stays_raw() {
        let value = json!({
            "file":"/tmp/tiếng text.ts","startLine":1,"startOffset":2,"endLine":3,"endOffset":4,
            "refactor":"Extract Symbol","action":"constant_scope_0","extension":{"version":7}
        });
        let args = RefactorArgs::parse(&value).unwrap();
        let raw = json!({"type":"response","success":true,"body":{"edits":[],"extension":[1,2]}});
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"workspace/executeCommand","params":{
                        "command":"typescript.tsserverRequest","arguments":["getEditsForRefactor",value]
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":raw})),
            ],
            async move |connection| {
                assert_eq!(
                    get_edits_for_refactor(connection, &args).await.unwrap(),
                    raw
                );
            },
        );
    }

    #[test]
    fn generic_execute_cannot_send_an_arbitrary_tsserver_request() {
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"workspace/executeCommand","params":{
                        "command":"example.command","arguments":[{"nested":[4]}]
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":"complete"})),
            ],
            async move |connection| {
                assert_eq!(
                    execute(
                        connection.clone(),
                        &Command {
                            title: "Unsupported".into(),
                            command: "typescript.tsserverRequest".into(),
                            arguments: Some(vec![json!("arbitrary")]),
                        }
                    )
                    .await,
                    Err(Error::Unsupported)
                );
                assert_eq!(
                    execute(
                        connection,
                        &Command {
                            title: "Supported".into(),
                            command: "example.command".into(),
                            arguments: Some(vec![json!({"nested":[4]})]),
                        }
                    )
                    .await
                    .unwrap(),
                    "complete"
                );
            },
        );
    }

    #[test]
    fn malformed_refactor_arguments_are_rejected_before_a_request() {
        for value in [
            json!("arbitrary"),
            json!({"file":"/tmp/a.ts","startLine":0,"startOffset":2,"refactor":"Extract Symbol","action":"constant_scope_0"}),
            json!({"file":"/tmp/a.ts","startLine":1,"startOffset":2,"endLine":4,"refactor":"Extract Symbol","action":"constant_scope_0"}),
        ] {
            assert!(matches!(
                RefactorArgs::parse(&value),
                Err(Error::Protocol(_))
            ));
        }
    }
}
