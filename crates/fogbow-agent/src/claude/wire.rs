//! Claude Code stream-json messages.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::{
    event::{AgentEvent, Decision, PromptPart, ToolKind, ToolStatus, ToolSubject, TurnEnd},
    ndjson::MAX_LINE_BYTES,
};

pub const SIGN_IN_HINT: &str = "If it asks you to sign in, run `claude` once in a terminal.";

pub enum Message {
    Event(AgentEvent),
    Tool(ToolCall),
    Permission(Permission),
    ControlResponse { request_id: String, success: bool },
}

pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub input: Value,
}

impl ToolCall {
    pub fn event(&self) -> AgentEvent {
        let kind = tool_kind(&self.name);
        let detail = tool_detail(&self.name, &self.input);
        let subject = detail.as_ref().and_then(|detail| match kind {
            ToolKind::Read | ToolKind::Edit => Some(ToolSubject::Path(detail.into())),
            ToolKind::Run => Some(ToolSubject::Command(detail.clone())),
            ToolKind::Other => None,
        });
        AgentEvent::ToolCall {
            id: self.id.clone(),
            kind,
            title: self.name.clone(),
            subject,
            detail,
            edit: None,
        }
    }
}

pub struct Permission {
    pub request_id: String,
    pub tool_use_id: Option<String>,
    pub name: String,
    pub input: Value,
}

impl Permission {
    pub fn event(&self) -> AgentEvent {
        AgentEvent::PermissionRequest {
            request_id: self.request_id.clone(),
            tool: tool_kind(&self.name),
            title: self.name.clone(),
            detail: tool_detail(&self.name, &self.input)
                .or_else(|| (!self.input.is_null()).then(|| self.input.to_string())),
            edit: None,
        }
    }
}

pub fn tool_kind(name: &str) -> ToolKind {
    match name {
        "Read" | "Grep" | "Glob" => ToolKind::Read,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ToolKind::Edit,
        "Bash" => ToolKind::Run,
        _ => ToolKind::Other,
    }
}

fn tool_detail(name: &str, input: &Value) -> Option<String> {
    let key = match tool_kind(name) {
        ToolKind::Read | ToolKind::Edit => "file_path",
        ToolKind::Run => "command",
        ToolKind::Other => return None,
    };
    input[key].as_str().map(str::to_owned)
}

#[derive(Default)]
pub struct Decoder {
    message_id: Option<String>,
    streamed: HashSet<String>,
    tools: HashSet<String>,
    tool_blocks: HashMap<u64, ToolBlock>,
    break_before_text: bool,
    has_text: bool,
}

struct ToolBlock {
    call: ToolCall,
    input_json: Option<String>,
}

impl Decoder {
    pub fn decode(&mut self, line: &Value, mut emit: impl FnMut(Message)) {
        let event = match line["type"].as_str() {
            Some("system") if line["subtype"] == "init" => {
                line["session_id"]
                    .as_str()
                    .map(|id| AgentEvent::SessionReady {
                        session_id: id.into(),
                        can_load: true,
                    })
            }
            Some("stream_event") if line["parent_tool_use_id"].is_null() => {
                self.stream(&line["event"], &mut emit);
                None
            }
            Some("assistant") if line["parent_tool_use_id"].is_null() => {
                self.assistant(&line["message"], &mut emit);
                None
            }
            Some("user") => {
                if let Some(blocks) = line["message"]["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "tool_result"
                            && let Some(id) = block["tool_use_id"].as_str()
                        {
                            let status = if block["is_error"] == true {
                                ToolStatus::Failed
                            } else {
                                ToolStatus::Completed
                            };
                            emit(Message::Event(AgentEvent::ToolUpdate {
                                id: id.into(),
                                status,
                                detail: content_text(&block["content"]),
                                edit: None,
                            }));
                        }
                    }
                }
                None
            }
            Some("result") => {
                *self = Self::default();
                Some(AgentEvent::TurnEnd(parse_result(line)))
            }
            Some("control_request") if line["request"]["subtype"] == "can_use_tool" => {
                let request = &line["request"];
                if let (Some(id), Some(name)) =
                    (line["request_id"].as_str(), request["tool_name"].as_str())
                {
                    emit(Message::Permission(Permission {
                        request_id: id.into(),
                        tool_use_id: request["tool_use_id"].as_str().map(str::to_owned),
                        name: name.into(),
                        input: request["input"].clone(),
                    }));
                }
                None
            }
            Some("control_cancel_request") => {
                line["request_id"]
                    .as_str()
                    .map(|id| AgentEvent::PermissionCancelled {
                        request_id: id.into(),
                    })
            }
            Some("control_response") => {
                let response = &line["response"];
                if let Some(request_id) = response["request_id"].as_str() {
                    emit(Message::ControlResponse {
                        request_id: request_id.into(),
                        success: response["subtype"] == "success",
                    });
                }
                None
            }
            _ => None,
        };
        if let Some(event) = event {
            emit(Message::Event(event));
        }
    }

    fn stream(&mut self, event: &Value, emit: &mut impl FnMut(Message)) {
        let index = event["index"].as_u64();
        match event["type"].as_str() {
            Some("message_start") => {
                self.message_id = event["message"]["id"].as_str().map(str::to_owned);
                self.tool_blocks.clear();
            }
            Some("content_block_start") => {
                let block = &event["content_block"];
                if block["type"] != "text" {
                    self.break_before_text = true;
                } else if let Some(text) = block["text"].as_str().filter(|text| !text.is_empty()) {
                    self.stream_text(text, emit);
                }
                if let (Some(index), Some(call)) = (index, parse_tool(block)) {
                    self.tool_blocks.insert(
                        index,
                        ToolBlock {
                            call,
                            input_json: Some(String::new()),
                        },
                    );
                }
            }
            Some("content_block_delta") => {
                let delta = &event["delta"];
                match delta["type"].as_str() {
                    Some("text_delta") => {
                        if let Some(text) = delta["text"].as_str() {
                            self.stream_text(text, emit);
                        }
                    }
                    Some("thinking_delta") => {
                        if let Some(thought) = delta["thinking"].as_str() {
                            emit(Message::Event(AgentEvent::ThoughtDelta(thought.into())));
                        }
                    }
                    Some("input_json_delta") => {
                        if let (Some(block), Some(part)) = (
                            index.and_then(|index| self.tool_blocks.get_mut(&index)),
                            delta["partial_json"].as_str(),
                        ) && let Some(input) = &mut block.input_json
                        {
                            if part.len() <= MAX_LINE_BYTES - input.len() {
                                input.push_str(part);
                            } else {
                                block.input_json = None;
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("content_block_stop") => {
                if let Some(mut block) = index.and_then(|index| self.tool_blocks.remove(&index))
                    && let Some(input) = block.input_json
                {
                    if !input.is_empty() {
                        let Ok(parsed) = serde_json::from_str(&input) else {
                            return;
                        };
                        block.call.input = parsed;
                    }
                    self.tool(block.call, emit);
                }
            }
            _ => {}
        }
    }

    fn stream_text(&mut self, text: &str, emit: &mut impl FnMut(Message)) {
        if let Some(id) = &self.message_id {
            self.streamed.insert(id.clone());
        }
        self.text(text, emit);
    }

    fn assistant(&mut self, message: &Value, emit: &mut impl FnMut(Message)) {
        let streamed = message["id"]
            .as_str()
            .is_some_and(|id| self.streamed.contains(id));
        let Some(blocks) = message["content"].as_array() else {
            return;
        };
        for block in blocks {
            if let Some(call) = parse_tool(block) {
                self.tool(call, emit);
            } else if !streamed {
                if block["type"] == "text" {
                    if let Some(text) = block["text"].as_str() {
                        self.text(text, emit);
                    }
                } else {
                    self.break_before_text = true;
                }
            }
        }
    }

    fn tool(&mut self, call: ToolCall, emit: &mut impl FnMut(Message)) {
        if self.tools.insert(call.id.clone()) {
            self.break_before_text = true;
            emit(Message::Tool(call));
        }
    }

    fn text(&mut self, text: &str, emit: &mut impl FnMut(Message)) {
        if text.is_empty() {
            return;
        }
        if self.break_before_text && self.has_text {
            emit(Message::Event(AgentEvent::TextBreak));
        }
        self.break_before_text = false;
        self.has_text = true;
        emit(Message::Event(AgentEvent::TextDelta(text.into())));
    }
}

fn parse_tool(block: &Value) -> Option<ToolCall> {
    (block["type"] == "tool_use").then_some(())?;
    Some(ToolCall {
        id: block["id"].as_str()?.into(),
        name: block["name"].as_str()?.into(),
        input: block["input"].clone(),
    })
}

fn content_text(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.into());
    }
    let text = content
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

fn parse_result(line: &Value) -> TurnEnd {
    if line["is_error"] != true {
        return TurnEnd::EndTurn;
    }
    let mut errors = line["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>();
    if let Some(result) = line["result"].as_str().filter(|text| !text.is_empty())
        && !errors.contains(&result)
    {
        errors.insert(0, result);
    }
    let reason = if errors.is_empty() {
        "Claude Code reported an error.".into()
    } else {
        errors.join("\n")
    };
    TurnEnd::Error(error_with_hint(&reason))
}

pub(super) fn error_with_hint(reason: &str) -> String {
    format!("{reason}\n{SIGN_IN_HINT}")
}

pub fn initialize(request_id: &str) -> Value {
    request(request_id, json!({"subtype": "initialize", "hooks": null}))
}

pub fn interrupt(request_id: &str) -> Value {
    request(request_id, json!({"subtype": "interrupt"}))
}

fn request(id: &str, body: Value) -> Value {
    json!({"type": "control_request", "request_id": id, "request": body})
}

pub fn user_turn(session_id: Option<&str>, parts: Vec<PromptPart>) -> Value {
    let content = parts
        .into_iter()
        .map(|part| match part {
            PromptPart::Text(text) => text,
            PromptPart::FileRef { path } => format!("@{}", path.display()),
            PromptPart::FileContent { path, text } => format!("{}\n{text}", path.display()),
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    json!({
        "type": "user",
        "message": {"role": "user", "content": content},
        "parent_tool_use_id": null,
        "session_id": session_id.unwrap_or("default"),
    })
}

pub fn permission_response(
    request_id: &str,
    input: Value,
    decision: Decision,
    interrupt: bool,
) -> Value {
    let response = match decision {
        Decision::Allow => json!({"behavior": "allow", "updatedInput": input}),
        Decision::Deny { message } if interrupt => {
            json!({"behavior": "deny", "message": message, "interrupt": true})
        }
        Decision::Deny { message } => json!({"behavior": "deny", "message": message}),
    };
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
}
