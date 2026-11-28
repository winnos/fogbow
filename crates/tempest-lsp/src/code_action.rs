//! Literal code actions and exact server data for deferred resolution.
use crate::{
    command::{self, Command, RefactorArgs},
    diagnostics::Diagnostic,
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range, path_to_uri},
    workspace_edit::{self, WorkspaceEdit},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};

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
        Value::Array(actions) => Ok(actions
            .into_iter()
            .enumerate()
            .filter_map(|(index, raw)| match parse(raw) {
                Ok(action) => Some(action),
                Err(_) => {
                    eprintln!("tempest-lsp: skipped malformed code action at index {index}");
                    None
                }
            })
            .collect()),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Preview,
    Apply,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Delivered {
    Edit {
        edit: WorkspaceEdit,
        /// TsserverRequest edits use UTF-16, regardless of the connection encoding.
        source: EditSource,
        /// Position in the initiating document after applying the edit.
        rename: Option<Position>,
    },
    /// Commit the edit before executing the advertised command.
    EditThenCommand {
        edit: WorkspaceEdit,
        source: EditSource,
        command: Command,
    },
    /// Apply-only. The edit arrived as a separate lifecycle ApplyEdit event.
    Held,
    PreviewUnavailable,
}

impl Delivered {
    pub fn source(&self) -> Option<EditSource> {
        match self {
            Self::Edit { source, .. } | Self::EditThenCommand { source, .. } => Some(*source),
            Self::Held => Some(EditSource::HeldApplyEdit),
            Self::PreviewUnavailable => None,
        }
    }
}

const APPLY_REFACTORING: &str = "_typescript.applyRefactoring";

fn is_refactor_kind(kind: &str) -> bool {
    matches!(
        kind,
        "refactor.extract.constant"
            | "refactor.extract.function"
            | "refactor.extract.type"
            | "refactor.extract.interface"
            | "refactor.inline.variable"
    ) || kind.starts_with("refactor.rewrite.")
}

impl Action {
    pub fn is_supported(&self) -> bool {
        self.raw["disabled"].is_null()
            && self.kind.as_deref().is_none_or(|kind| {
                matches!(kind, "quickfix" | "source")
                    || kind.starts_with("quickfix.")
                    || kind.starts_with("source.")
                    || is_refactor_kind(kind)
            })
    }
}

pub async fn deliver(
    connection: Connection,
    uri: &str,
    action: &Action,
    purpose: Purpose,
) -> Result<Delivered, Error> {
    if !action.is_supported() {
        return Err(Error::Unsupported);
    }
    let resolved;
    let (action, source) = if action.edit.is_none()
        && (action.command.is_none() || !action.raw["data"].is_null())
        && connection
            .capabilities
            .code_action
            .as_ref()
            .is_some_and(|options| options.resolve)
    {
        resolved = resolve(connection.clone(), action).await?;
        if !resolved.is_supported() {
            return Err(Error::Unsupported);
        }
        (&resolved, EditSource::Resolved)
    } else {
        (action, EditSource::Inline)
    };
    if let Some(edit) = &action.edit {
        return match &action.command {
            Some(command) if followup_supported(&connection, command) => {
                Ok(Delivered::EditThenCommand {
                    edit: edit.clone(),
                    source,
                    command: command.clone(),
                })
            }
            Some(_) => Err(Error::Protocol(
                "The code action's follow-up command is unsupported".into(),
            )),
            None => Ok(Delivered::Edit {
                edit: edit.clone(),
                source,
                rename: None,
            }),
        };
    }
    let advertised = |name| advertised(&connection, name);
    if let Some(command) = &action.command {
        let allowed = match command.command.as_str() {
            APPLY_REFACTORING if action.kind.as_deref().is_some_and(is_refactor_kind) => {
                let args = command
                    .arguments
                    .as_deref()
                    .and_then(|arguments| arguments.first())
                    .ok_or(Error::Unsupported)
                    .and_then(RefactorArgs::parse)?;
                if !advertised("typescript.tsserverRequest") {
                    return Err(Error::Unsupported);
                }
                let response = command::get_edits_for_refactor(connection, &args).await?;
                let (edit, rename) =
                    command::convert_refactor_edit(&response, uri, existing_file_uri)?;
                return Ok(Delivered::Edit {
                    edit,
                    source: EditSource::TsserverRequest,
                    rename,
                });
            }
            "_typescript.applyCodeActionCommand"
            | "_typescript.applyFixAllCodeAction"
            | "_typescript.organizeImports" => true,
            _ => false,
        };
        if purpose == Purpose::Apply && allowed && advertised(command.command.as_str()) {
            command::execute(connection, command).await?;
            return Ok(Delivered::Held);
        }
    }
    match purpose {
        Purpose::Preview => Ok(Delivered::PreviewUnavailable),
        Purpose::Apply => Err(Error::Unsupported),
    }
}

fn advertised(connection: &Connection, name: &str) -> bool {
    connection
        .capabilities
        .execute_commands
        .iter()
        .any(|command| command == name)
}

fn followup_supported(connection: &Connection, command: &Command) -> bool {
    !matches!(
        command.command.as_str(),
        APPLY_REFACTORING | "typescript.tsserverRequest"
    ) && advertised(connection, &command.command)
}

/// Execute the follow-up of an already committed code action.
pub async fn execute_followup(connection: Connection, command: &Command) -> Result<(), Error> {
    if !followup_supported(&connection, command) {
        return Err(Error::Unsupported);
    }
    command::execute(connection, command).await.map(|_| ())
}

fn existing_file_uri(path: &Path) -> Result<String, Error> {
    if !path.is_file() {
        return Err(Error::Protocol(
            "tsserver refactor target is not an existing file".into(),
        ));
    }
    path_to_uri(path)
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

    #[test]
    fn malformed_code_action_does_not_hide_its_valid_neighbors() {
        let point = Position {
            line: 0,
            character: 0,
        };
        let range = Range {
            start: point,
            end: point,
        };
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"textDocument/codeAction","params":{
                        "textDocument":{"uri":URI},"range":range,"context":{"diagnostics":[],"triggerKind":1}
                    }}),
                ),
                Send(reply(
                    1,
                    json!([
                        {"title":"First","kind":"quickfix"},
                        {"title":"Invalid","edit":{"documentChanges":false}},
                        {"title":"Last","kind":"refactor.extract.constant"}
                    ]),
                )),
            ],
            async move |connection| {
                let actions = request(connection, URI, range, &[], &[], Trigger::Invoked)
                    .await
                    .unwrap();
                assert_eq!(
                    actions
                        .iter()
                        .map(|row| row.title.as_str())
                        .collect::<Vec<_>>(),
                    ["First", "Last"]
                );
            },
        );
    }

    #[test]
    fn inline_code_action_keeps_its_advertised_followup() {
        let action = parse(
            json!({"title":"Fix", "kind":"quickfix", "edit":{"changes":{URI:[]}},
                "command":{"title":"Continue", "command":"example.followup", "arguments":[7]}
            }),
        )
        .unwrap();
        exchange(vec![], async move |mut connection| {
            Arc::make_mut(&mut connection.capabilities).execute_commands =
                vec!["example.followup".into()];
            let result = deliver(connection, URI, &action, Purpose::Preview)
                .await
                .unwrap();
            assert!(
                matches!(result, Delivered::EditThenCommand { command, source: EditSource::Inline, .. }
                if command.command == "example.followup" && command.arguments == Some(vec![json!(7)]))
            );
        });
    }

    #[test]
    fn an_unadvertised_followup_cannot_be_silently_omitted() {
        let action = parse(
            json!({"title":"Fix", "kind":"quickfix", "edit":{"changes":{URI:[]}},
                "command":{"title":"Continue", "command":"example.followup"}
            }),
        )
        .unwrap();
        exchange(vec![], async move |connection| {
            assert!(matches!(
                deliver(connection, URI, &action, Purpose::Apply).await,
                Err(Error::Protocol(message)) if message.contains("follow-up command is unsupported")
            ));
        });
    }

    #[test]
    fn data_backed_command_resolves_before_it_can_execute() {
        let raw = json!({"title":"Fix","kind":"quickfix","data":{"id":1},
            "command":{"title":"Continue","command":"example.followup"}});
        let mut resolved = raw.clone();
        resolved["edit"] = json!({"changes":{URI:[]}});
        exchange(
            vec![
                Expect(json!({"jsonrpc":"2.0","id":1,"method":"codeAction/resolve","params":raw})),
                Send(reply(1, resolved)),
            ],
            async move |mut connection| {
                let caps = Arc::make_mut(&mut connection.capabilities);
                caps.code_action = Some(crate::capabilities::CodeActionOptions { resolve: true });
                caps.execute_commands = vec!["example.followup".into()];
                let result = deliver(connection, URI, &parse(raw).unwrap(), Purpose::Preview)
                    .await
                    .unwrap();
                assert_eq!(result.source(), Some(EditSource::Resolved));
            },
        );
    }

    #[test]
    fn tsserver_new_file_edit_is_delivered_without_executing_the_refactor() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("source.ts");
        let created = directory.path().canonicalize().unwrap().join("created.ts");
        std::fs::write(&original, "export const value = 1;").unwrap();
        let action = refactor(&original, "refactor.extract.constant");
        let args = json!(["getEditsForRefactor", action["command"]["arguments"][0]]);
        let response = json!({"edits":[{
            "fileName":created, "isNewFile":true,
            "textChanges":[{"start":{"line":1,"offset":1},"end":{"line":1,"offset":1},"newText":"export const value = 1;"}]
        }]});
        exchange(
            vec![
                Expect(command_frame(1, "typescript.tsserverRequest", &args)),
                Send(reply(1, response)),
            ],
            async move |mut connection| {
                Arc::make_mut(&mut connection.capabilities).execute_commands = vec![
                    APPLY_REFACTORING.into(),
                    "typescript.tsserverRequest".into(),
                ];
                let uri = path_to_uri(&original).unwrap();
                let delivery = deliver(connection, &uri, &parse(action).unwrap(), Purpose::Preview)
                    .await
                    .unwrap();
                let Delivered::Edit {
                    edit,
                    source: EditSource::TsserverRequest,
                    ..
                } = delivery
                else {
                    panic!("new file was not staged: {delivery:?}");
                };
                assert!(matches!(&edit.operations[..], [
                    workspace_edit::Operation::Create { uri: target, .. },
                    workspace_edit::Operation::Edit { uri, .. }
                ] if target == uri && *uri == url::Url::from_file_path(&created).unwrap().as_str()));
                assert!(!created.exists());
            },
        );
    }

    fn refactor(path: &Path, kind: &str) -> Value {
        json!({"title":"Extract","kind":kind,"command":{
            "title":"Extract","command":"_typescript.applyRefactoring","arguments":[{
                "file":path,"startLine":1,"startOffset":11,"endLine":1,"endOffset":14,
                "refactor":"Extract Symbol","action":"constant_scope_0","extension":{"nested":[1,null]}
            }]
        }})
    }

    fn command_frame(id: u32, name: &str, arguments: &Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"method":"workspace/executeCommand","params":{
            "command":name,"arguments":arguments
        }})
    }

    fn reply(id: u32, result: Value) -> Value {
        json!({"jsonrpc":"2.0","id":id,"result":result})
    }

    #[test]
    fn deliver_uses_inline_then_resolve_then_tsserver() {
        use crate::{
            capabilities::CodeActionOptions, lifecycle::Encoding, workspace_edit::Operation,
        };

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("tiếng text.ts");
        std::fs::write(&path, "\"tiếng 😀\"a+b;").unwrap();
        let uri = path_to_uri(&path).unwrap();
        let command_only = refactor(&path, "refactor.extract.constant");
        let unresolved = json!({"title":"Fix","kind":"quickfix","data":{"opaque":true}});
        let mut resolved = unresolved.clone();
        resolved["edit"] = json!({"changes":{URI:[]}});
        let mut inline = json!({"title":"Inline","kind":"quickfix"});
        inline["edit"] = resolved["edit"].clone();
        let result = json!({"type":"response","success":true,"body":{"edits":[{
            "fileName":path,"textChanges":[{
                "start":{"line":1,"offset":11},"end":{"line":1,"offset":14},"newText":"local"
            }]
        }]}});
        let args = &command_only["command"]["arguments"];
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"codeAction/resolve","params":unresolved}),
                ),
                Send(reply(1, resolved)),
                Expect(command_frame(
                    2,
                    "typescript.tsserverRequest",
                    &json!(["getEditsForRefactor", args[0]]),
                )),
                Send(reply(2, result)),
            ],
            async move |mut connection| {
                connection.encoding = Encoding::Utf8;
                let caps = Arc::make_mut(&mut connection.capabilities);
                caps.code_action = Some(CodeActionOptions { resolve: true });
                caps.execute_commands = vec![
                    "_typescript.applyRefactoring".into(),
                    "typescript.tsserverRequest".into(),
                ];
                for (raw, purpose, source) in [
                    (inline, Purpose::Apply, EditSource::Inline),
                    (unresolved, Purpose::Preview, EditSource::Resolved),
                    (
                        command_only.clone(),
                        Purpose::Apply,
                        EditSource::TsserverRequest,
                    ),
                ] {
                    let delivered =
                        deliver(connection.clone(), &uri, &parse(raw).unwrap(), purpose)
                            .await
                            .unwrap();
                    assert_eq!(delivered.source(), Some(source));
                    if source == EditSource::TsserverRequest {
                        let Delivered::Edit { edit, .. } = delivered else {
                            panic!("expected a converted edit");
                        };
                        let [
                            Operation::Edit {
                                uri: target, edits, ..
                            },
                        ] = edit.operations.as_slice()
                        else {
                            panic!("expected one document edit");
                        };
                        assert_eq!(target, &uri);
                        assert_eq!(edits[0].range.start.character, 10);
                        assert_eq!(edits[0].range.end.character, 13);
                    }
                }
                Arc::make_mut(&mut connection.capabilities)
                    .execute_commands
                    .pop();
                let action = parse(command_only).unwrap();
                assert_eq!(
                    deliver(connection.clone(), &uri, &action, Purpose::Preview).await,
                    Err(Error::Unsupported)
                );
                assert_eq!(
                    deliver(connection, &uri, &action, Purpose::Apply).await,
                    Err(Error::Unsupported)
                );
            },
        );
    }

    #[test]
    fn deliver_refuses_to_execute_an_unvalidated_typescript_refactor() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.ts");
        std::fs::write(&path, "const value = a+b;").unwrap();
        let raw = refactor(&path, "refactor.extract.constant");
        for response in [
            json!({"error":{"code":-32603,"message":"Internal error"}}),
            json!({"result":null}),
            json!({"result":{"edits":"x"}}),
            json!({"result":{"success":false,"message":"Refactor failed"}}),
            json!({"result":{"type":"response","success":true,"body":{
                "notApplicableReason":"Selection changed",
                "edits":[{"fileName":path,"textChanges":[{
                    "start":{"line":1,"offset":15},"end":{"line":1,"offset":18},"newText":"local"
                }]}]
            }}}),
        ] {
            let mut preview_reply = response.clone();
            preview_reply["jsonrpc"] = json!("2.0");
            preview_reply["id"] = json!(1);
            let mut apply_reply = preview_reply.clone();
            apply_reply["id"] = json!(2);
            let args = &raw["command"]["arguments"];
            let r2_args = json!(["getEditsForRefactor", args[0]]);
            let action = parse(raw.clone()).unwrap();
            exchange(
                vec![
                    Expect(command_frame(1, "typescript.tsserverRequest", &r2_args)),
                    Send(preview_reply),
                    Expect(command_frame(2, "typescript.tsserverRequest", &r2_args)),
                    Send(apply_reply),
                ],
                async move |mut connection| {
                    Arc::make_mut(&mut connection.capabilities).execute_commands = vec![
                        "_typescript.applyRefactoring".into(),
                        "typescript.tsserverRequest".into(),
                    ];
                    let preview = deliver(connection.clone(), URI, &action, Purpose::Preview).await;
                    let apply = deliver(connection, URI, &action, Purpose::Apply).await;
                    assert!(preview.is_err(), "{response}");
                    assert_eq!(apply, preview, "{response}");
                },
            );
        }
    }

    #[test]
    fn deliver_refuses_disabled_kinds_and_unapproved_or_unadvertised_commands() {
        let mut disabled = refactor(Path::new("/project/source.ts"), "refactor.extract.constant");
        disabled["disabled"] = json!({"reason":"Selection changed"});
        let commands = [
            refactor(Path::new("/project/source.ts"), "refactor.move.newFile"),
            refactor(Path::new("/project/source.ts"), "refactor.inline.function"),
            disabled,
            json!({"title":"Generic","command":"typescript.tsserverRequest","arguments":["other"]}),
            json!({"title":"Unexpected","command":"server.custom"}),
            json!({"title":"Unavailable","command":"_typescript.organizeImports"}),
        ];
        exchange(
            vec![
                Expect(command_frame(
                    1,
                    "_typescript.applyFixAllCodeAction",
                    &json!([7]),
                )),
                Send(reply(1, Value::Null)),
            ],
            async move |mut connection| {
                Arc::make_mut(&mut connection.capabilities).execute_commands = vec![
                    "_typescript.applyRefactoring".into(),
                    "typescript.tsserverRequest".into(),
                    "server.custom".into(),
                    "_typescript.applyFixAllCodeAction".into(),
                ];
                for raw in commands {
                    let action = parse(raw.clone()).unwrap();
                    assert_eq!(
                        deliver(connection.clone(), URI, &action, Purpose::Apply).await,
                        Err(Error::Unsupported),
                        "{raw}"
                    );
                }
                let fix_all = parse(json!({
                    "title":"Fix all","command":"_typescript.applyFixAllCodeAction","arguments":[7]
                }))
                .unwrap();
                assert_eq!(
                    deliver(connection, URI, &fix_all, Purpose::Apply).await,
                    Ok(Delivered::Held)
                );
            },
        );
    }
}
