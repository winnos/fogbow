//! JSON with comments and trailing commas, retaining source ranges for validation.
use jsonc_parser::{ParseOptions, parse_to_ast};
pub use jsonc_parser::{ast::Value, common::Ranged};
use std::fmt;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigError {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl ConfigError {
    /// `offset` is a byte boundary from the parsed node's source range.
    pub fn at(file: &str, source: &str, offset: usize, message: impl Into<String>) -> Self {
        let mut line = 1;
        let mut column = 1;
        for (index, ch) in source[..offset].char_indices() {
            if index == 0 && ch == '\u{feff}' {
                continue;
            }
            if ch == '\n' || ch == '\r' && source.as_bytes().get(index + 1) != Some(&b'\n') {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        Self {
            file: file.to_owned(),
            line,
            column,
            message: message.into(),
        }
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.file, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ConfigError {}

pub fn parse<'a>(file: &str, source: &'a str) -> Result<Value<'a>, ConfigError> {
    let options = ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_non_finite_numbers: false,
        allow_extended_string_escapes: false,
    };
    let parsed_source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let parsed = parse_to_ast(parsed_source, &Default::default(), &options).map_err(|error| {
        ConfigError {
            file: file.to_owned(),
            line: error.line_display(),
            column: error.column_display(),
            message: error.kind().to_string(),
        }
    })?;
    let mut value = parsed
        .value
        .ok_or_else(|| ConfigError::at(file, source, 0, "Expected a JSON value"))?;
    if parsed_source.len() != source.len() {
        offset_ranges(&mut value, source.len() - parsed_source.len());
    }
    Ok(value)
}

// Keep every AST range relative to the caller's original text, which validators
// use for serde slices and error positions. The BOM itself has no display column.
fn offset_ranges(value: &mut Value<'_>, offset: usize) {
    use jsonc_parser::ast::ObjectPropName;
    let shift = |range: &mut jsonc_parser::common::Range| {
        range.start += offset;
        range.end += offset;
    };
    let range = match value {
        Value::Object(object) => {
            for property in &mut object.properties {
                shift(&mut property.range);
                shift(match &mut property.name {
                    ObjectPropName::String(name) => &mut name.range,
                    ObjectPropName::Word(name) => &mut name.range,
                });
                offset_ranges(&mut property.value, offset);
            }
            &mut object.range
        }
        Value::Array(array) => {
            for element in &mut array.elements {
                offset_ranges(element, offset);
            }
            &mut array.range
        }
        Value::StringLit(value) => &mut value.range,
        Value::NumberLit(value) => &mut value.range,
        Value::BooleanLit(value) => &mut value.range,
        Value::NullKeyword(value) => &mut value.range,
    };
    shift(range);
}
