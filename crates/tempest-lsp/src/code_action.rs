//! Literal code actions and exact server data for deferred resolution.
use crate::{
    command::Command,
    diagnostics::Diagnostic,
    lifecycle::Connection,
    rpc::Error,
    sync::Range,
    workspace_edit::{self, WorkspaceEdit},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: String,
    pub kind: Option<String>,
    pub preferred: bool,
    pub edit: Option<WorkspaceEdit>,
    pub command: Option<Command>,
    pub raw: Arc<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditSource {
    Inline,
    Resolved,
    TsserverRequest,
    HeldApplyEdit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    Invoked,
    Automatic,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Literal {
    title: String,
    kind: Option<String>,
    #[serde(default)]
    is_preferred: bool,
    edit: Option<Value>,
    command: Option<Command>,
}

fn parse(raw: Value) -> Result<Action, Error> {
    let invalid =
        |error: serde_json::Error| Error::Protocol(format!("invalid code action: {error}"));
    let raw = Arc::new(raw);
    if raw["command"].is_string() {
        let command = Command::deserialize(raw.as_ref()).map_err(invalid)?;
        return Ok(Action {
            title: command.title.clone(),
            kind: None,
            preferred: false,
            edit: None,
            command: Some(command),
            raw,
        });
    }
    let literal = Literal::deserialize(raw.as_ref()).map_err(invalid)?;
    Ok(Action {
        title: literal.title,
        kind: literal.kind,
        preferred: literal.is_preferred,
        edit: literal
            .edit
            .as_ref()
            .map(workspace_edit::parse)
            .transpose()?,
        command: literal.command,
        raw,
    })
}

pub async fn request(
    connection: Connection,
    uri: &str,
    range: Range,
    diagnostics: &[Diagnostic],
    only: &[&str],
    trigger: Trigger,
) -> Result<Vec<Action>, Error> {
    let trigger_kind = match trigger {
        Trigger::Invoked => 1,
        Trigger::Automatic => 2,
    };
    let mut context = json!({"diagnostics":diagnostics,"triggerKind":trigger_kind});
    if !only.is_empty() {
        context["only"] = json!(only);
    }
    let result = connection
        .router
        .request(
            "textDocument/codeAction",
            json!({"textDocument":{"uri":uri},"range":range,"context":context}),
        )
        .await?;
    match result {
        Value::Null => Ok(Vec::new()),
        Value::Array(actions) => actions.into_iter().map(parse).collect(),
        _ => Err(Error::Protocol(
            "expected a code action array or null".into(),
        )),
    }
}

pub async fn resolve(connection: Connection, action: &Action) -> Result<Action, Error> {
    parse(
        connection
            .router
            .request("codeAction/resolve", action.raw.as_ref().clone())
            .await?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rpc::exchange,
        test_support::Step::{Expect, Send},
    };

    const URI: &str = "file:///source.ts";

    #[test]
    fn code_actions_round_trip_diagnostics_and_resolve_the_original_action() {
        let diagnostics = json!([{
            "range":{"start":{"line":0,"character":1},"end":{"line":0,"character":3}},
            "severity":1,"code":2322,"source":"typescript","message":"Type mismatch",
            "tags":[1],"data":{"tracking":[null,"tiếng",42]}
        }]);
        let range = serde_json::from_value(diagnostics[0]["range"].clone()).unwrap();
        let parsed = serde_json::from_value::<Vec<Diagnostic>>(diagnostics.clone()).unwrap();
        let unresolved = json!({"title":"Fix it","kind":"quickfix","isPreferred":true,"data":{"id":"opaque","extension":42}});
        let mut resolved = unresolved.clone();
        resolved["edit"] = json!({"changes":{URI:[]}});
        let bare = json!({"title":"Format","command":"example.format","arguments":[5]});
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"textDocument/codeAction","params":{
                        "textDocument":{"uri":URI},"range":range,"context":{
                            "only":["quickfix"],"diagnostics":diagnostics,"triggerKind":1
                        }
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":[unresolved,bare]})),
                Expect(
                    json!({"jsonrpc":"2.0","id":2,"method":"codeAction/resolve","params":unresolved}),
                ),
                Send(json!({"jsonrpc":"2.0","id":2,"result":resolved})),
            ],
            async move |connection| {
                let rows = request(
                    connection.clone(),
                    URI,
                    range,
                    &parsed,
                    &["quickfix"],
                    Trigger::Invoked,
                )
                .await
                .unwrap();
                assert_eq!(rows.len(), 2);
                assert_eq!(rows[0].title, "Fix it");
                assert_eq!(rows[0].kind.as_deref(), Some("quickfix"));
                assert!(rows[0].preferred);
                assert_eq!(rows[0].raw.as_ref(), &unresolved);
                assert_eq!(rows[1].command.as_ref().unwrap().command, "example.format");
                assert_eq!(rows[1].raw.as_ref(), &bare);
                let action = resolve(connection, &rows[0]).await.unwrap();
                assert_eq!(action.edit.unwrap().operations.len(), 1);
                assert_eq!(action.raw.as_ref(), &resolved);
            },
        );
    }

    #[test]
    fn automatic_code_actions_without_a_filter_omit_only_and_accept_null() {
        let position = crate::sync::Position {
            line: 2,
            character: 4,
        };
        let range = Range {
            start: position,
            end: position,
        };
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"textDocument/codeAction","params":{
                        "textDocument":{"uri":URI},"range":range,"context":{"diagnostics":[],"triggerKind":2}
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":null})),
            ],
            async move |connection| {
                assert!(
                    request(connection, URI, range, &[], &[], Trigger::Automatic)
                        .await
                        .unwrap()
                        .is_empty()
                );
            },
        );
    }
}
