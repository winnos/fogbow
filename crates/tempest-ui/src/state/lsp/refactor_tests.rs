use super::{tests::Fixture, *};
use serde_json::{Value, json};
use std::time::Duration;
use tempest_lsp::{rpc::Error, workspace_edit};

const VERSION: u64 = 7;
const TEXT: &str = "let above = 1;\n😀name;\nlet below = 2;\n";
const COMMAND: &str = "_typescript.applyFixAllCodeAction";

const ACTIONS: &str = r#"
    if method == 'textDocument/codeAction':
        send(dict(id=message['id'], result=[dict(
            title='Fix all', kind='quickfix', isPreferred=True,
            command=dict(title='Fix all', command='_typescript.applyFixAllCodeAction', arguments=[7])
        )]))
"#;

const HELD_COMMAND: &str = r#"
    if method == 'workspace/executeCommand':
        execute = message['id']
        send(dict(id='apply', method='workspace/applyEdit',
                  params=dict(label='Fix all', edit=dict(changes={}))))
    if message.get('id') == 'apply' and method is None:
        if message['result']['applied']:
            send(dict(id='rename', method='_typescript.rename',
                      params=dict(textDocument=dict(uri=opened_uri), position=dict(line=1, character=2))))
        else:
            send(dict(id=execute, result=None))
    if message.get('id') == 'rename' and method is None:
        send(dict(id=execute, result=None))
    if method == 'test/exit':
        os._exit(9)
"#;

fn fixture(hooks: &str) -> Fixture {
    let fixture = Fixture::new(false);
    let source = std::fs::read_to_string(&fixture.server)
        .unwrap()
        .replace(
            "result=dict(capabilities={})",
            "result=dict(capabilities=dict(codeActionProvider=dict(resolveProvider=True), \
             executeCommandProvider=dict(commands=['_typescript.applyFixAllCodeAction', \
             '_typescript.applyRefactoring', 'typescript.tsserverRequest'])))",
        )
        .replace(
            "        diagnostic = dict(",
            "        opened_uri = doc['uri']\n        diagnostic = dict(",
        )
        .replace(
            "    if method == 'shutdown':",
            &format!("{hooks}\n    if method == 'shutdown':"),
        );
    std::fs::write(&fixture.server, source).unwrap();
    fixture
}

async fn next(events: &mut mpsc::UnboundedReceiver<Event>) -> Event {
    tokio::time::timeout(Duration::from_secs(8), events.recv())
        .await
        .expect("session event timed out")
        .expect("session stopped")
}

async fn open(
    fixture: &Fixture,
) -> (
    Session,
    mpsc::UnboundedReceiver<Event>,
    DocumentKey,
    Connection,
) {
    let path = fixture.root.join("refactor.ts");
    std::fs::write(&path, TEXT).unwrap();
    let key = DocumentKey::new(path).unwrap();
    let (session, mut events) =
        Session::start(fixture.root.clone(), true, fixture.environment.clone());
    session.send(Command::Open {
        key: key.clone(),
        language: "typescript".into(),
        version: VERSION,
        buffer: Buffer::new(TEXT),
    });
    let connection = loop {
        match next(&mut events).await {
            Event::State {
                connection: Some(connection),
                ..
            } => break connection,
            Event::Error(error) => panic!("{error}"),
            _ => (),
        }
    };
    (session, events, key, connection)
}

fn send(
    session: &Session,
    key: Option<&DocumentKey>,
    generation: u64,
    version: u64,
    query: Query,
) -> oneshot::Receiver<Result<Answer, Error>> {
    let (reply, answer) = oneshot::channel();
    session.send(Command::Request {
        key: key.cloned(),
        generation,
        version,
        query,
        reply,
    });
    answer
}

async fn answer(incoming: oneshot::Receiver<Result<Answer, Error>>) -> Result<Answer, Error> {
    tokio::time::timeout(Duration::from_secs(8), incoming)
        .await
        .expect("request did not finish")
        .expect("session dropped the request")
}

fn actions(trigger: code_action::Trigger) -> Query {
    let start = TEXT.find("name").unwrap();
    Query::CodeActions {
        range: start..start + "name".len(),
        only: vec!["quickfix".into(), "refactor".into()],
        trigger,
    }
}

async fn fetch(
    session: &Session,
    key: &DocumentKey,
    connection: &Connection,
) -> code_action::Action {
    let result = answer(send(
        session,
        Some(key),
        connection.generation,
        VERSION,
        actions(code_action::Trigger::Invoked),
    ))
    .await
    .unwrap();
    let Answer::CodeActions(mut actions) = result else {
        panic!("expected code actions, got {result:?}");
    };
    assert_eq!(actions.len(), 1);
    actions.pop().unwrap()
}

fn deliver(action: code_action::Action) -> Query {
    Query::Deliver {
        action,
        purpose: code_action::Purpose::Apply,
    }
}

fn frame(messages: &[Value], method: &str) -> Value {
    let mut matching = messages
        .iter()
        .filter(|message| message["method"] == method);
    let message = matching
        .next()
        .unwrap_or_else(|| panic!("missing {method} frame"));
    assert!(matching.next().is_none(), "duplicate {method} frame");
    assert!(message["id"].is_number());
    message["params"].clone()
}

enum ObservedApply {
    Unsolicited(Responder),
    Held(ApplyResponder),
}

impl ObservedApply {
    fn respond(self, result: Result<Value, ResponseError>) {
        match self {
            Self::Unsolicited(responder) => responder.respond(result),
            Self::Held(responder) => responder.respond(result),
        }
    }
}

async fn apply_event(events: &mut mpsc::UnboundedReceiver<Event>) -> (ObservedApply, bool) {
    loop {
        match next(events).await {
            Event::ApplyEdit {
                responder,
                unsolicited,
                ..
            } => return (ObservedApply::Unsolicited(responder), unsolicited),
            Event::HeldApplyEdit { responder, .. } => {
                return (ObservedApply::Held(responder), false);
            }
            Event::Error(error) => panic!("{error}"),
            _ => (),
        }
    }
}

#[test]
fn code_actions_echo_caret_line_diagnostics_and_request_context() {
    tests::runtime().block_on(async {
        let fixture = fixture(ACTIONS);
        let source = std::fs::read_to_string(&fixture.server).unwrap().replace(
            "diagnostics=[diagnostic]",
            r#"diagnostics=[
                diagnostic,
                dict(range=dict(start=dict(line=0, character=4), end=dict(line=1, character=0)),
                    message='ends before the caret line'),
                dict(range=dict(start=dict(line=0, character=4), end=dict(line=1, character=1)),
                    message='spans the caret line', severity=2),
                dict(range=dict(start=dict(line=1, character=0), end=dict(line=1, character=2)),
                    message='hint from TypeScript', severity=4, code=6133, source='typescript',
                    tags=[1], data=dict(fixId=7)),
                dict(range=dict(start=dict(line=2, character=0), end=dict(line=2, character=2)),
                    message='below the caret line')
            ]"#,
        );
        std::fs::write(&fixture.server, source).unwrap();
        let (session, mut events, key, connection) = open(&fixture).await;
        while !matches!(next(&mut events).await, Event::Diagnostics { local: VERSION, .. }) {}
        let result = answer(send(&session, Some(&key), connection.generation, VERSION,
            actions(code_action::Trigger::Automatic))).await.unwrap();
        let Answer::CodeActions(actions) = result else {
            panic!("expected code actions, got {result:?}");
        };
        assert!(matches!(&actions[..], [action] if action.title == "Fix all"
            && action.kind.as_deref() == Some("quickfix") && action.preferred
            && action.command.as_ref().is_some_and(|command| command.command == COMMAND)));
        let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
        session.shutdown().await;
        assert_eq!(frame(&fixture.messages(), "textDocument/codeAction"), json!({
            "textDocument":{"uri":uri},
            "range":{"start":{"line":1,"character":2},"end":{"line":1,"character":6}},
            "context":{"only":["quickfix","refactor"],"triggerKind":2,"diagnostics":[
                {"range":{"start":{"line":0,"character":4},"end":{"line":1,"character":1}},
                    "message":"spans the caret line","severity":2},
                {"range":{"start":{"line":1,"character":0},"end":{"line":1,"character":2}},
                    "message":"hint from TypeScript","severity":4,"code":6133,"source":"typescript",
                    "tags":[1],"data":{"fixId":7}}
            ]}
        }));
    });
}

#[test]
fn delivery_resolves_the_original_action_and_maps_its_edit() {
    tests::runtime().block_on(async {
        let fixture = fixture(
            r#"
    if method == 'textDocument/codeAction':
        send(dict(id=message['id'], result=[dict(title='Resolve me', data=dict(key=42))]))
    if method == 'codeAction/resolve':
        result = dict(message['params'], edit=dict(changes={opened_uri:[]}))
        send(dict(id=message['id'], result=result))
"#,
        );
        let (session, _, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let result = answer(send(
            &session,
            Some(&key),
            connection.generation,
            VERSION,
            Query::Deliver {
                action,
                purpose: code_action::Purpose::Preview,
            },
        ))
        .await
        .unwrap();
        let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
        let edit = workspace_edit::parse(&json!({"changes":{(&uri):[]}})).unwrap();
        assert!(
            matches!(result, Answer::Delivered(code_action::Delivered::Edit {
            edit: actual, source: code_action::EditSource::Resolved, rename: None, client_followup: None,
        }) if actual == edit)
        );
        session.shutdown().await;
        assert_eq!(
            frame(&fixture.messages(), "codeAction/resolve"),
            json!({
                "title":"Resolve me","data":{"key":42}
            })
        );
    });
}

#[test]
fn prepare_rename_and_rename_use_the_snapshot_and_keep_protocol_positions() {
    tests::runtime().block_on(async {
        let fixture = fixture(r#"
    if method == 'textDocument/prepareRename':
        send(dict(id=message['id'], result=dict(placeholder='name', range=dict(
            start=dict(line=1, character=2), end=dict(line=1, character=6)))))
    if method == 'textDocument/rename':
        send(dict(id=message['id'], result=dict(documentChanges=[
            dict(textDocument=dict(uri=opened_uri, version=1), edits=[])
        ])))
"#);
        let (session, _, key, connection) = open(&fixture).await;
        let query = |query| send(&session, Some(&key), connection.generation, VERSION, query);
        let byte = TEXT.find("name").unwrap();
        let range = Range { start: Position { line: 1, character: 2 }, end: Position { line: 1, character: 6 } };
        let prepared = answer(query(Query::PrepareRename { byte })).await.unwrap();
        assert!(matches!(prepared, Answer::PrepareRename(Some(rename::Prepared::Placeholder {
            range: actual, placeholder
        })) if actual == range && placeholder == "name"));
        let new_name = "newName";
        let renamed = answer(query(Query::Rename { byte, new_name: new_name.into() })).await.unwrap();
        let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
        let expected = workspace_edit::parse(&json!({"documentChanges":[
            {"textDocument":{"uri":uri,"version":1},"edits":[]}
        ]})).unwrap();
        assert!(matches!(renamed, Answer::WorkspaceEdit { edit: Some(edit), encoding: Encoding::Utf16 } if edit == expected));
        session.shutdown().await;
        let messages = fixture.messages();
        assert_eq!(frame(&messages, "textDocument/prepareRename"), json!({
            "textDocument":{"uri":uri},"position":{"line":1,"character":2}
        }));
        assert_eq!(frame(&messages, "textDocument/rename"), json!({
            "textDocument":{"uri":uri},"position":{"line":1,"character":2},"newName":"newName"
        }));
    });
}

#[test]
fn will_rename_files_runs_without_a_document_and_maps_import_edits() {
    tests::runtime().block_on(async {
        let fixture = fixture(r#"
    if method == 'workspace/willRenameFiles':
        send(dict(id=message['id'], result=dict(changes={'file:///importer.ts':[
            dict(range=dict(start=dict(line=0, character=9), end=dict(line=0, character=15)), newText='./new')
        ]})))
"#);
        let (session, _, _, connection) = open(&fixture).await;
        let result = answer(send(&session, None, connection.generation, 0, Query::WillRenameFiles {
            renames: vec![file_ops::FileRename {
                old_uri: "file:///old.ts".into(), new_uri: "file:///new.ts".into(),
            }],
        })).await.unwrap();
        let edit = workspace_edit::parse(&json!({"changes":{"file:///importer.ts":[
            {"range":{"start":{"line":0,"character":9},"end":{"line":0,"character":15}},"newText":"./new"}
        ]}})).unwrap();
        assert!(matches!(result, Answer::WorkspaceEdit { edit: Some(actual), encoding: Encoding::Utf16 } if actual == edit));
        session.shutdown().await;
        assert_eq!(frame(&fixture.messages(), "workspace/willRenameFiles"), json!({"files":[
            {"oldUri":"file:///old.ts","newUri":"file:///new.ts"}
        ]}));
    });
}

#[test]
fn apply_edit_holds_the_command_and_forwards_the_followup_rename() {
    tests::runtime().block_on(async {
        let mut fixture = fixture(&format!("{ACTIONS}{HELD_COMMAND}"));
        fixture.environment.log = None;
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let mut result = send(
            &session,
            Some(&key),
            connection.generation,
            VERSION,
            deliver(action),
        );
        let (responder, server) = loop {
            if let Event::HeldApplyEdit {
                server,
                encoding,
                label,
                edit,
                responder,
                owner,
            } = next(&mut events).await
            {
                assert_eq!(owner.generation, connection.generation);
                assert_eq!(owner.key, key);
                assert_eq!(owner.version, VERSION);
                assert_ne!(owner.request_id, 0);
                assert_eq!(encoding, Encoding::Utf16);
                assert_eq!(label.as_deref(), Some("Fix all"));
                assert_eq!(edit, workspace_edit::parse(&json!({"changes":{}})).unwrap());
                break (responder, server);
            }
        };
        let blocked = send(
            &session,
            Some(&key),
            connection.generation,
            VERSION,
            deliver(fetch(&session, &key, &connection).await),
        );
        assert_eq!(
            answer(blocked).await.unwrap_err(),
            Error::Protocol(REFACTOR_PREVIEW_WAITING.into())
        );
        assert!(
            tokio::time::timeout(
                fixture.environment.request_timeout + Duration::from_millis(200),
                &mut result,
            )
            .await
            .is_err(),
            "command timed out while awaiting the user's decision"
        );
        responder.respond(Ok(json!({"applied":true})));
        let uri = tempest_lsp::sync::key_to_uri(&key).unwrap();
        loop {
            if let Event::RenameRequest {
                server: actual,
                generation,
                encoding,
                uri: target,
                position,
                responder,
            } = next(&mut events).await
            {
                assert_eq!(actual, server);
                assert_eq!(generation, connection.generation);
                assert_eq!(encoding, Encoding::Utf16);
                assert_eq!(target, uri);
                assert_eq!(
                    position,
                    Position {
                        line: 1,
                        character: 2
                    }
                );
                responder.respond(Ok(Value::Null));
                break;
            }
        }
        assert!(matches!(
            answer(result).await,
            Ok(Answer::Delivered(code_action::Delivered::Held))
        ));
        session.shutdown().await;
        let messages = fixture.messages();
        assert_eq!(
            frame(&messages, "workspace/executeCommand"),
            json!({"command":COMMAND,"arguments":[7]})
        );
        assert!(
            messages.contains(&json!({"jsonrpc":"2.0","id":"apply","result":{"applied":true}}))
        );
        assert!(messages.contains(&json!({"jsonrpc":"2.0","id":"rename","result":null})));
    });
}

#[test]
fn dropping_an_apply_responder_cancels_the_edit_and_releases_the_next_delivery() {
    tests::runtime().block_on(async {
        let fixture = fixture(&format!("{ACTIONS}{HELD_COMMAND}"));
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let request = |action| {
            send(
                &session,
                Some(&key),
                connection.generation,
                VERSION,
                deliver(action),
            )
        };
        let first = request(action.clone());
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(!unsolicited);
        drop(responder);
        let second = request(action);
        assert!(matches!(
            answer(first).await,
            Ok(Answer::Delivered(code_action::Delivered::Held))
        ));
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(!unsolicited);
        drop(responder);
        assert!(matches!(
            answer(second).await,
            Ok(Answer::Delivered(code_action::Delivered::Held))
        ));
        session.shutdown().await;
        let cancelled = json!({"jsonrpc":"2.0","id":"apply","result":{
            "applied":false,"failureReason":"cancelled"
        }});
        assert_eq!(
            fixture
                .messages()
                .iter()
                .filter(|message| **message == cancelled)
                .count(),
            2
        );
    });
}

#[test]
fn execute_command_without_an_apply_edit_keeps_the_normal_timeout() {
    tests::runtime().block_on(async {
        let fixture = fixture(ACTIONS);
        let (session, _, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let started = Instant::now();
        let result = send(
            &session,
            Some(&key),
            connection.generation,
            VERSION,
            deliver(action),
        );
        assert_eq!(
            answer(result).await.unwrap_err(),
            Error::Protocol("Language request timed out".into())
        );
        assert!(started.elapsed() >= fixture.environment.request_timeout);
        session.shutdown().await;
        let messages = fixture.messages();
        assert_eq!(
            frame(&messages, "workspace/executeCommand"),
            json!({"command":COMMAND,"arguments":[7]})
        );
        let execute = messages
            .iter()
            .find(|message| message["method"] == "workspace/executeCommand")
            .unwrap();
        assert!(messages.contains(
            &json!({"jsonrpc":"2.0","method":"$/cancelRequest","params":{"id":execute["id"]}})
        ));
    });
}

#[test]
fn a_push_during_the_tsserver_edit_lookup_is_unsolicited_and_does_not_suspend_timeout() {
    tests::runtime().block_on(async {
        let fixture = fixture(r#"
    if method == 'textDocument/codeAction':
        args = dict(file=opened_uri, startLine=2, startOffset=3, refactor='Extract Symbol', action='constant_scope_0')
        send(dict(id=message['id'], result=[dict(title='Extract constant', kind='refactor.extract.constant',
            command=dict(title='Extract constant', command='_typescript.applyRefactoring', arguments=[args]))]))
    if method == 'workspace/executeCommand':
        send(dict(id='unexpected', method='workspace/applyEdit', params=dict(edit=dict(changes={}))))
"#);
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let result = send(&session, Some(&key), connection.generation, VERSION, deliver(action));
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(unsolicited);
        assert_eq!(answer(result).await.unwrap_err(), Error::Protocol("Language request timed out".into()));
        drop(responder);
        session.shutdown().await;
        assert_eq!(frame(&fixture.messages(), "workspace/executeCommand")["command"], "typescript.tsserverRequest");
    });
}

#[test]
fn server_exit_while_an_edit_is_held_errors_the_command_and_recovers() {
    tests::runtime().block_on(async {
        let fixture = fixture(&format!("{ACTIONS}{HELD_COMMAND}"));
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let result = send(
            &session,
            Some(&key),
            connection.generation,
            VERSION,
            deliver(action),
        );
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(!unsolicited);
        connection
            .router
            .notify("test/exit", Value::Null)
            .await
            .unwrap();
        assert_eq!(answer(result).await.unwrap_err(), Error::Closed);
        let fresh = loop {
            if let Event::State {
                connection: Some(fresh),
                ..
            } = next(&mut events).await
            {
                break fresh;
            }
        };
        assert_eq!(fresh.generation, connection.generation + 1);
        drop(responder);
        assert_eq!(fetch(&session, &key, &fresh).await.title, "Fix all");
        session.shutdown().await;
    });
}

#[test]
fn stale_action_delivery_sends_no_tsserver_request() {
    tests::runtime().block_on(async {
        let fixture = fixture(r#"
    if method == 'textDocument/codeAction':
        args = dict(file=opened_uri, startLine=2, startOffset=3, endLine=2, endOffset=7,
                    refactor='Extract Symbol', action='constant_scope_0')
        send(dict(id=message['id'], result=[dict(title='Extract constant', kind='refactor.extract.constant',
            command=dict(title='Extract constant', command='_typescript.applyRefactoring', arguments=[args]))]))
    if method == 'workspace/executeCommand':
        send(dict(id=message['id'], result=None))
"#);
        let (session, _, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        session.send(Command::Change { key: key.clone(), records: vec![], version: VERSION + 1 });
        for (version, stale) in [(VERSION, true), (VERSION + 1, false)] {
            let result = answer(send(&session, Some(&key), connection.generation, version, Query::Deliver {
                action: action.clone(), purpose: code_action::Purpose::Preview,
            })).await;
            if stale {
                assert!(matches!(result, Ok(Answer::Stale)));
            } else {
                assert!(matches!(result, Err(Error::Protocol(_))));
            }
        }
        session.shutdown().await;
        assert_eq!(frame(&fixture.messages(), "workspace/executeCommand"), json!({
            "command":"typescript.tsserverRequest",
            "arguments":["getEditsForRefactor", action.raw["command"]["arguments"][0]]
        }));
    });
}

#[test]
fn an_unsolicited_apply_edit_reaches_the_consumer_flagged_for_refusal() {
    tests::runtime().block_on(async {
        let fixture = fixture(
            r#"
    if method == 'test/push':
        send(dict(id='unsolicited', method='workspace/applyEdit',
                  params=dict(label='Unexpected', edit=dict(changes={}))))
"#,
        );
        let (session, mut events, _, connection) = open(&fixture).await;
        connection
            .router
            .notify("test/push", Value::Null)
            .await
            .unwrap();
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(unsolicited);
        responder.respond(Ok(json!({"applied":false})));
        session.shutdown().await;
        assert!(fixture.messages().contains(&json!({
            "jsonrpc":"2.0","id":"unsolicited","result":{"applied":false}
        })));
    });
}

#[test]
fn a_command_that_stalls_after_the_held_reply_times_out() {
    tests::runtime().block_on(async {
        let fixture = fixture(&format!("{ACTIONS}\n    if method == 'workspace/executeCommand':\n        send(dict(id='apply', method='workspace/applyEdit', params=dict(edit=dict(changes={{}}))))\n"));
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let result = send(&session, Some(&key), connection.generation, VERSION, deliver(action));
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(!unsolicited);
        responder.respond(Ok(json!({"applied":false})));
        let result = tokio::time::timeout(fixture.environment.request_timeout * 3, result).await;
        assert_eq!(result.expect("answered preview holds the command slot indefinitely").unwrap().unwrap_err(),
            Error::Protocol("Language request timed out".into()));
        session.shutdown().await;
    });
}

#[test]
fn a_delayed_push_after_the_origin_closes_is_refused() {
    tests::runtime().block_on(async {
        let fixture = fixture(&format!("{ACTIONS}\n    if method == 'workspace/executeCommand':\n        execute = message['id']\n    if method == 'test/push':\n        send(dict(id='apply', method='workspace/applyEdit', params=dict(edit=dict(changes={{}}))))\n"));
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let _result = send(&session, Some(&key), connection.generation, VERSION, deliver(action));
        // Ensure the frame is sent while the origin is open.
        loop {
            if fixture.messages().iter().any(|message| message["method"] == "workspace/executeCommand") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        session.send(Command::Close(key));
        loop {
            if fixture.messages().iter().any(|message| message["method"] == "textDocument/didClose") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        connection.router.notify("test/push", Value::Null).await.unwrap();
        let (_, unsolicited) = apply_event(&mut events).await;
        assert!(unsolicited, "closed origin's delayed edit still owns a preview");
        session.shutdown().await;
    });
}

#[test]
fn a_cancelled_command_that_does_not_drain_restarts_the_transport() {
    tests::runtime().block_on(async {
        let fixture = fixture(&format!(
            "{ACTIONS}\n    if method == 'workspace/executeCommand':\n        send(dict(id='apply', method='workspace/applyEdit', params=dict(edit=dict(changes={{}}))))\n"
        ));
        let (session, mut events, key, connection) = open(&fixture).await;
        let action = fetch(&session, &key, &connection).await;
        let result = send(
            &session,
            Some(&key),
            connection.generation,
            VERSION,
            deliver(action),
        );
        let (responder, unsolicited) = apply_event(&mut events).await;
        assert!(!unsolicited);
        drop(responder);
        drop(result);
        let fresh = loop {
            if let Event::State {
                connection: Some(fresh),
                ..
            } = next(&mut events).await
            {
                break fresh;
            }
        };
        assert_eq!(fresh.generation, connection.generation + 1);
        assert_eq!(fetch(&session, &key, &fresh).await.title, "Fix all");
        session.shutdown().await;
    });
}
