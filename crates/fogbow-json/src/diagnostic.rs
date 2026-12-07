use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// UTF-8 byte offsets into the original document.
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub keyword: Option<&'static str>,
    pub schema_path: Option<String>,
}
