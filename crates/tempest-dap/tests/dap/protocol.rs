use serde_json::{Value, json};
use tempest_dap::protocol::{
    Capabilities, Event, ExceptionFilter, Message, Request, Response, Source, SourceBreakpoint,
    StackFrame, UNSUPPORTED_CONDITIONAL_BREAKPOINTS, UNSUPPORTED_HIT_CONDITIONAL_BREAKPOINTS,
    UNSUPPORTED_LOG_POINTS, unsupported_reason,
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
    let breakpoint = SourceBreakpoint::line(4);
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

#[test]
fn source_breakpoint_serialises_hit_condition_and_omits_it_when_absent() {
    let line = SourceBreakpoint::line(4);
    let hit = SourceBreakpoint {
        hit_condition: Some("2".into()),
        ..line.clone()
    };
    let wire = json!({"line": 4, "hitCondition": "2"});
    assert_eq!(serde_json::to_value(&hit).unwrap(), wire);
    assert_eq!(
        serde_json::from_value::<SourceBreakpoint>(wire).unwrap(),
        hit
    );
    assert_eq!(serde_json::to_value(line).unwrap(), json!({"line": 4}));
}

#[test]
fn completion_range_maps_utf16_offsets_to_bytes() {
    let text = "x\n😀.name";
    let mut item: tempest_dap::protocol::CompletionItem =
        serde_json::from_value(json!({"label": "name", "start": 5, "length": 4})).unwrap();
    assert_eq!(tempest_dap::completion_range(text, &item), Some(7..11));
    item.length = None;
    assert_eq!(tempest_dap::completion_range(text, &item), Some(7..7));
    item.start = Some(3);
    assert_eq!(tempest_dap::completion_range(text, &item), None);
    item.start = Some(2);
    item.length = Some(1);
    assert_eq!(tempest_dap::completion_range(text, &item), None);
    item.length = Some(8);
    assert_eq!(tempest_dap::completion_range(text, &item), None);
    item.length = Some(u32::MAX);
    assert_eq!(tempest_dap::completion_range(text, &item), None);
}

#[test]
fn completion_range_is_none_without_a_start() {
    let item = serde_json::from_value(json!({"label": "name", "length": 2})).unwrap();
    assert_eq!(tempest_dap::completion_range("name", &item), None);
}

#[test]
fn capabilities_decode_the_breakpoint_flags_and_exception_filters() {
    let capabilities: Capabilities = serde_json::from_value(json!({
        "supportsConditionalBreakpoints": true,
        "supportsHitConditionalBreakpoints": true,
        "supportsLogPoints": true,
        "supportsConfigurationDoneRequest": true,
        "exceptionBreakpointFilters": [
            {"filter": "all", "label": "Caught Exceptions"},
            {"filter": "uncaught", "label": "Uncaught Exceptions",
             "description": "Stops on uncaught exceptions", "default": true}
        ]
    }))
    .unwrap();
    assert_eq!(
        capabilities,
        Capabilities {
            conditional: true,
            hit_conditional: true,
            log_points: true,
            exception_filters: vec![
                ExceptionFilter {
                    filter: "all".into(),
                    label: "Caught Exceptions".into(),
                    description: None,
                    default: false,
                },
                ExceptionFilter {
                    filter: "uncaught".into(),
                    label: "Uncaught Exceptions".into(),
                    description: Some("Stops on uncaught exceptions".into()),
                    default: true,
                },
            ],
            completions: false,
        }
    );
    assert_eq!(
        serde_json::from_value::<Capabilities>(json!({})).unwrap(),
        Capabilities::default()
    );
}

#[test]
fn unsupported_reason_names_the_first_missing_capability() {
    let mut capabilities = Capabilities::default();
    let breakpoint = SourceBreakpoint {
        condition: Some("i > 0".into()),
        hit_condition: Some("2".into()),
        log_message: Some("i = {i}".into()),
        ..SourceBreakpoint::line(7)
    };
    assert_eq!(
        unsupported_reason(&breakpoint, &capabilities),
        Some(UNSUPPORTED_LOG_POINTS)
    );
    capabilities.log_points = true;
    assert_eq!(
        unsupported_reason(&breakpoint, &capabilities),
        Some(UNSUPPORTED_CONDITIONAL_BREAKPOINTS)
    );
    capabilities.conditional = true;
    assert_eq!(
        unsupported_reason(&breakpoint, &capabilities),
        Some(UNSUPPORTED_HIT_CONDITIONAL_BREAKPOINTS)
    );
    capabilities.hit_conditional = true;
    assert_eq!(unsupported_reason(&breakpoint, &capabilities), None);
    assert_eq!(
        unsupported_reason(&SourceBreakpoint::line(7), &Capabilities::default()),
        None
    );
}
