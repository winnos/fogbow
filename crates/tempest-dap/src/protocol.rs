use serde::{Deserialize, Serialize};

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
#[serde(default)]
pub struct Capabilities {
    #[serde(rename = "supportsConditionalBreakpoints")]
    pub conditional: bool,
    #[serde(rename = "supportsHitConditionalBreakpoints")]
    pub hit_conditional: bool,
    #[serde(rename = "supportsLogPoints")]
    pub log_points: bool,
    #[serde(rename = "exceptionBreakpointFilters")]
    pub exception_filters: Vec<ExceptionFilter>,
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

impl Response {
    pub fn error_text(&self) -> String {
        self.message
            .as_deref()
            .or_else(|| self.body["error"]["format"].as_str())
            .unwrap_or("request failed")
            .to_owned()
    }
}
