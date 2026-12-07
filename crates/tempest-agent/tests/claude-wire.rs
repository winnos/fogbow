use serde_json::{Value, json};
use tempest_agent::{
    claude::wire::{self, Decoder, Message},
    event::{AgentEvent, Decision, PromptPart, ToolKind, ToolStatus, ToolSubject, TurnEnd},
    ndjson::{LineSplitter, Record},
};

fn fixture(text: &str) -> Vec<AgentEvent> {
    let mut splitter = LineSplitter::default();
    let mut decoder = Decoder::default();
    let mut events = Vec::new();
    let mut decode = |record| {
        let Record::Json(line) = record else {
            panic!("invalid fixture line")
        };
        decoder.decode(&line, |message| match message {
            Message::Event(event) => events.push(event),
            Message::Tool(tool) => events.push(tool.event()),
            Message::Permission(permission) => events.push(permission.event()),
            Message::ControlResponse { .. } => panic!("unexpected control response"),
        });
    };
    splitter.push(text.as_bytes(), &mut decode);
    splitter.finish().into_iter().for_each(decode);
    events
}

#[test]
fn text_and_thought_deltas_are_not_repeated_by_the_completed_message() {
    assert_eq!(
        fixture(include_str!("fixtures/claude/text-turn.ndjson")),
        [
            AgentEvent::SessionReady {
                session_id: "sess-fixture-0001".into(),
                can_load: true
            },
            AgentEvent::ThoughtDelta("Considering.".into()),
            AgentEvent::TextDelta("Hello, ".into()),
            AgentEvent::TextDelta("world.".into()),
            AgentEvent::TurnEnd(TurnEnd::EndTurn),
        ]
    );
}

#[test]
fn interleaved_tools_split_text_even_when_one_message_has_three_assistant_lines() {
    assert_eq!(
        fixture(include_str!("fixtures/claude/tool-turn.ndjson")),
        [
            AgentEvent::TextDelta("Let me read it.".into()),
            AgentEvent::ToolCall {
                id: "toolu_fixture_01".into(),
                kind: ToolKind::Read,
                title: "Read".into(),
                subject: Some(ToolSubject::Path("{ROOT}/src/lib.rs".into())),
                detail: Some("{ROOT}/src/lib.rs".into()),
                edit: None,
            },
            AgentEvent::TextBreak,
            AgentEvent::TextDelta("Now the fix.".into()),
            AgentEvent::ToolUpdate {
                id: "toolu_fixture_01".into(),
                status: ToolStatus::Completed,
                detail: Some("fixture output".into()),
                edit: None,
            },
            AgentEvent::ToolCall {
                id: "toolu_fixture_02".into(),
                kind: ToolKind::Run,
                title: "Bash".into(),
                subject: Some(ToolSubject::Command("pwd".into())),
                detail: Some("pwd".into()),
                edit: None,
            },
            AgentEvent::TextBreak,
            AgentEvent::TextDelta("Done.".into()),
            AgentEvent::ToolUpdate {
                id: "toolu_fixture_02".into(),
                status: ToolStatus::Failed,
                detail: Some("fixture failure".into()),
                edit: None,
            },
            AgentEvent::TurnEnd(TurnEnd::EndTurn),
        ]
    );
}

#[test]
fn permission_lifecycle_events_keep_the_request_id() {
    assert_eq!(
        fixture(include_str!("fixtures/claude/edit-permission.ndjson")),
        [AgentEvent::PermissionRequest {
            request_id: "perm-fixture-01".into(),
            tool: ToolKind::Edit,
            title: "Edit".into(),
            detail: Some("{ROOT}/src/lib.rs".into()),
            edit: None,
        }]
    );
    assert_eq!(
        fixture(include_str!("fixtures/claude/cancelled-permission.ndjson")),
        [AgentEvent::PermissionCancelled {
            request_id: "perm-fixture-01".into()
        }]
    );
}

#[test]
fn errors_include_agent_text_and_the_sign_in_hint() {
    assert_eq!(
        fixture(include_str!("fixtures/claude/error-result.ndjson")),
        [AgentEvent::TurnEnd(TurnEnd::Error(
            "Login required.\nRun the agent login flow.\nIf it asks you to sign in, run `claude` once in a terminal.".into(),
        ))]
    );
}

#[test]
fn unknown_and_nested_messages_are_ignored() {
    assert!(fixture(include_str!("fixtures/claude/unknown-events.ndjson")).is_empty());
}

#[test]
fn host_messages_match_the_wire_envelopes() {
    let input = json!({"file_path": "{ROOT}/src/lib.rs", "content": "fixture"});
    let cases = [
        (
            wire::initialize("init-fixture"),
            r#"{"request":{"hooks":null,"subtype":"initialize"},"request_id":"init-fixture","type":"control_request"}"#,
        ),
        (
            wire::user_turn(None, vec![PromptPart::Text("Hello".into())]),
            r#"{"message":{"content":"Hello","role":"user"},"parent_tool_use_id":null,"session_id":"default","type":"user"}"#,
        ),
        (
            wire::permission_response("perm-fixture", input.clone(), Decision::Allow, false),
            r#"{"response":{"request_id":"perm-fixture","response":{"behavior":"allow","updatedInput":{"content":"fixture","file_path":"{ROOT}/src/lib.rs"}},"subtype":"success"},"type":"control_response"}"#,
        ),
        (
            wire::permission_response(
                "perm-fixture",
                input,
                Decision::Deny {
                    message: "Declined".into(),
                },
                false,
            ),
            r#"{"response":{"request_id":"perm-fixture","response":{"behavior":"deny","message":"Declined"},"subtype":"success"},"type":"control_response"}"#,
        ),
        (
            wire::interrupt("stop-fixture"),
            r#"{"request":{"subtype":"interrupt"},"request_id":"stop-fixture","type":"control_request"}"#,
        ),
    ];
    for (message, expected) in cases {
        assert_eq!(message, serde_json::from_str::<Value>(expected).unwrap());
    }
}
