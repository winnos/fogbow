use serde::{Deserialize, Serialize};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Message {
    Request(Request),
    Response(Response),
    Event(Event),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub seq: i64,
    pub command: String,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub arguments: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub seq: i64,
    pub request_seq: i64,
    pub success: bool,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub body: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: i64,
    pub event: String,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub body: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceBreakpoint {
    pub line: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(
        rename = "hitCondition",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub hit_condition: Option<String>,
    #[serde(
        rename = "logMessage",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub log_message: Option<String>,
}

impl SourceBreakpoint {
    pub fn line(line: u32) -> Self {
        Self {
            line,
            condition: None,
            hit_condition: None,
            log_message: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "CapabilitiesUpdate")]
pub struct Capabilities {
    pub conditional: bool,
    pub hit_conditional: bool,
    pub log_points: bool,
    pub exception_filters: Vec<ExceptionFilter>,
    pub completions: bool,
}

#[derive(Deserialize)]
pub(crate) struct CapabilitiesUpdate {
    #[serde(rename = "supportsConditionalBreakpoints")]
    conditional: Option<bool>,
    #[serde(rename = "supportsHitConditionalBreakpoints")]
    hit_conditional: Option<bool>,
    #[serde(rename = "supportsLogPoints")]
    log_points: Option<bool>,
    #[serde(rename = "exceptionBreakpointFilters")]
    exception_filters: Option<Vec<ExceptionFilter>>,
    #[serde(rename = "supportsCompletionsRequest")]
    completions: Option<bool>,
}

impl CapabilitiesUpdate {
    pub(crate) fn apply(self, capabilities: &mut Capabilities) {
        capabilities.conditional = self.conditional.unwrap_or(capabilities.conditional);
        capabilities.hit_conditional = self.hit_conditional.unwrap_or(capabilities.hit_conditional);
        capabilities.log_points = self.log_points.unwrap_or(capabilities.log_points);
        if let Some(filters) = self.exception_filters {
            capabilities.exception_filters = filters;
        }
        capabilities.completions = self.completions.unwrap_or(capabilities.completions);
    }
}

impl From<CapabilitiesUpdate> for Capabilities {
    fn from(update: CapabilitiesUpdate) -> Self {
        let mut capabilities = Self::default();
        update.apply(&mut capabilities);
        capabilities
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ExceptionFilter {
    pub filter: String,
    pub label: String,
    pub description: Option<String>,
    #[serde(default)]
    pub default: bool,
}

pub const UNSUPPORTED_LOG_POINTS: &str = "Debug adapter does not support logpoints";
pub const UNSUPPORTED_CONDITIONAL_BREAKPOINTS: &str =
    "Debug adapter does not support conditional breakpoints";
pub const UNSUPPORTED_HIT_CONDITIONAL_BREAKPOINTS: &str =
    "Debug adapter does not support breakpoint hit counts";

pub fn unsupported_reason(
    breakpoint: &SourceBreakpoint,
    capabilities: &Capabilities,
) -> Option<&'static str> {
    if breakpoint.log_message.is_some() && !capabilities.log_points {
        Some(UNSUPPORTED_LOG_POINTS)
    } else if breakpoint.condition.is_some() && !capabilities.conditional {
        Some(UNSUPPORTED_CONDITIONAL_BREAKPOINTS)
    } else if breakpoint.hit_condition.is_some() && !capabilities.hit_conditional {
        Some(UNSUPPORTED_HIT_CONDITIONAL_BREAKPOINTS)
    } else {
        None
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Breakpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    pub verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Thread {
    pub id: i64,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scope {
    pub name: String,
    #[serde(rename = "variablesReference")]
    pub variables_reference: i64,
    pub expensive: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    #[serde(rename = "variablesReference")]
    pub variables_reference: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EvaluateResult {
    pub result: String,
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub type_name: Option<String>,
    #[serde(rename = "variablesReference")]
    pub variables_reference: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct CompletionItem {
    pub label: String,
    pub text: Option<String>,
    #[serde(rename = "sortText")]
    pub sort_text: Option<String>,
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub start: Option<u32>,
    pub length: Option<u32>,
}

/// Map an adapter's absolute UTF-16 replacement range to a UTF-8 byte range.
pub fn completion_range(text: &str, item: &CompletionItem) -> Option<Range<usize>> {
    let start = item.start?;
    let end = start.checked_add(item.length.unwrap_or_default())?;
    Some(utf16_offset_to_byte(text, start)?..utf16_offset_to_byte(text, end)?)
}

fn utf16_offset_to_byte(text: &str, mut offset: u32) -> Option<usize> {
    for (byte, character) in text.char_indices() {
        if offset == 0 {
            return Some(byte);
        }
        offset = offset.checked_sub(character.len_utf16() as u32)?;
    }
    (offset == 0).then_some(text.len())
}

impl Response {
    pub fn error_text(&self) -> String {
        self.message
            .as_deref()
            .or_else(|| self.body["error"]["format"].as_str())
            .unwrap_or("request failed")
            .to_owned()
    }
}
