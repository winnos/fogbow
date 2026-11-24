use serde_json::{Value, json};
use tempest_dap::protocol::{
    Event, Message, Request, Response, Source, SourceBreakpoint, StackFrame,
};

#[test]
fn decodes_a_response_with_request_seq() {
    let response = serde_json::from_value::<Message>(json!({
        "type": "response", "seq": 4, "request_seq": 2, "success": true,
        "command": "threads", "body": {"threads": []}
    }))
    .unwrap();
    assert_eq!(
        response,
        Message::Response(Response {
            seq: 4,
            request_seq: 2,
            success: true,
            command: "threads".into(),
            message: None,
            body: json!({"threads": []})
        })
    );
}

#[test]
fn decodes_an_event_without_a_body() {
    let event = serde_json::from_value::<Message>(json!({
        "type": "event", "seq": 1, "event": "initialized"
    }))
    .unwrap();
    assert_eq!(
        event,
        Message::Event(Event {
            seq: 1,
            event: "initialized".into(),
            body: Value::Null
        })
    );
}

#[test]
fn encodes_a_request_without_null_arguments() {
    let request = Message::Request(Request {
        seq: 10,
        command: "configurationDone".into(),
        arguments: Value::Null,
    });
    let json = json!({"type": "request", "seq": 10, "command": "configurationDone"});
    assert_eq!(serde_json::to_value(&request).unwrap(), json);
    assert_eq!(serde_json::from_value::<Message>(json).unwrap(), request);
}

#[test]
fn source_breakpoint_omits_absent_condition_and_log_message() {
    let breakpoint = SourceBreakpoint {
        line: 4,
        condition: None,
        log_message: None,
    };
    assert_eq!(
        serde_json::to_value(breakpoint).unwrap(),
        json!({"line": 4})
    );
}

#[test]
fn decodes_a_js_debug_stack_frame_ignoring_unknown_fields() {
    let frame = serde_json::from_value::<StackFrame>(json!({
        "id": 15, "name": "global.add", "source": {"name": "app.js", "path": "/work/app.js"},
        "line": 2, "column": 15, "presentationHint": "normal", "canRestart": false
    }))
    .unwrap();
    assert_eq!(
        frame,
        StackFrame {
            id: 15,
            name: "global.add".into(),
            line: 2,
            column: 15,
            source: Some(Source {
                name: Some("app.js".into()),
                path: Some("/work/app.js".into())
            })
        }
    );
}

#[test]
fn error_text_prefers_message_then_body_error_format() {
    let mut response = Response {
        seq: 7,
        request_seq: 3,
        success: false,
        command: "evaluate".into(),
        message: Some("message".into()),
        body: json!({"error": {"format": "Uncaught ReferenceError"}}),
    };
    assert_eq!(response.error_text(), "message");
    response.message = None;
    assert_eq!(response.error_text(), "Uncaught ReferenceError");
    response.body = json!({"error": {"format": 123}});
    assert_eq!(response.error_text(), "request failed");
}
