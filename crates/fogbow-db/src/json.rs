use std::{
    collections::HashSet,
    fmt,
    io::{self, BufReader, Read, Write},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{
    Deserialize, Deserializer, Serializer,
    de::{MapAccess, Visitor},
    ser::SerializeMap,
};
use serde_json::Value as JsonValue;

use crate::Value;

#[derive(Debug)]
pub enum JsonError {
    Io(io::Error),
    InvalidJson { line: usize, column: usize },
    DuplicateColumn,
    FieldCount { expected: usize, actual: usize },
    InvalidCell,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::InvalidJson { line, column } => {
                write!(f, "Invalid JSON rows at line {line}, column {column}")
            }
            Self::DuplicateColumn => f.write_str("JSON column names must be unique"),
            Self::FieldCount { expected, actual } => {
                write!(f, "JSON row has {actual} fields, expected {expected}")
            }
            Self::InvalidCell => {
                f.write_str("JSON cells must be scalar values supported by the database")
            }
        }
    }
}

impl std::error::Error for JsonError {}

impl From<io::Error> for JsonError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Streams an array of JSON objects. Each object's keys follow the column order.
#[derive(Debug)]
pub struct JsonWriter<'a, W> {
    output: W,
    columns: &'a [String],
    has_rows: bool,
}

impl<'a, W: Write> JsonWriter<'a, W> {
    pub fn new(mut output: W, columns: &'a [String]) -> Result<Self, JsonError> {
        check_duplicates(columns.iter().map(String::as_str))?;
        output.write_all(b"[")?;
        Ok(Self {
            output,
            columns,
            has_rows: false,
        })
    }

    pub fn write_row(&mut self, row: &[Value]) -> Result<(), JsonError> {
        if row.len() != self.columns.len() {
            return Err(JsonError::FieldCount {
                expected: self.columns.len(),
                actual: row.len(),
            });
        }
        if self.has_rows {
            self.output.write_all(b",")?;
        }
        let mut serializer = serde_json::Serializer::new(&mut self.output);
        let mut object = serializer
            .serialize_map(Some(row.len()))
            .map_err(io::Error::from)?;
        for (column, value) in self.columns.iter().zip(row) {
            match value {
                Value::Null => object.serialize_entry(column, &()),
                Value::Int(value) => object.serialize_entry(column, value),
                Value::Real(value) if value.is_finite() => object.serialize_entry(column, value),
                Value::Real(value) => object.serialize_entry(column, &value.to_string()),
                Value::Text(value) => object.serialize_entry(column, value),
                Value::Bytes(value) => object.serialize_entry(column, &STANDARD.encode(value)),
            }
            .map_err(io::Error::from)?;
        }
        object.end().map_err(io::Error::from)?;
        self.has_rows = true;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), JsonError> {
        self.output.write_all(b"]")?;
        Ok(())
    }
}

/// An object's fields in input order. A missing key stays absent.
pub type JsonRow = Vec<(String, Value)>;

/// Read an array of objects with scalar values. Binary and non-finite values
/// remain strings until import can consult the target column types.
pub fn read_json(input: impl Read) -> Result<Vec<JsonRow>, JsonError> {
    let objects: Vec<Object> = serde_json::from_reader(BufReader::new(input)).map_err(|error| {
        if error.is_io() {
            JsonError::Io(error.into())
        } else {
            JsonError::InvalidJson {
                line: error.line(),
                column: error.column(),
            }
        }
    })?;
    objects
        .into_iter()
        .map(|Object(fields)| {
            check_duplicates(fields.iter().map(|(name, _)| name.as_str()))?;
            fields
                .into_iter()
                .map(|(name, value)| Ok((name, read_cell(value)?)))
                .collect()
        })
        .collect()
}

fn check_duplicates<'a>(names: impl Iterator<Item = &'a str>) -> Result<(), JsonError> {
    let mut seen = HashSet::new();
    for name in names {
        if !seen.insert(name) {
            return Err(JsonError::DuplicateColumn);
        }
    }
    Ok(())
}

fn read_cell(value: JsonValue) -> Result<Value, JsonError> {
    Ok(match value {
        JsonValue::Null => Value::Null,
        JsonValue::Bool(value) => Value::Int(i64::from(value)),
        JsonValue::String(value) => Value::Text(value),
        JsonValue::Number(number) => {
            if let Some(value) = number.as_i64() {
                Value::Int(value)
            } else if number.is_f64() {
                Value::Real(number.as_f64().ok_or(JsonError::InvalidCell)?)
            } else {
                return Err(JsonError::InvalidCell);
            }
        }
        _ => return Err(JsonError::InvalidCell),
    })
}

// A map visitor retains input order and duplicate keys until validation.
struct Object(Vec<(String, JsonValue)>);

impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor;

        impl<'de> Visitor<'de> for ObjectVisitor {
            type Value = Object;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Object, M::Error> {
                let mut fields = Vec::new();
                while let Some(entry) = map.next_entry()? {
                    fields.push(entry);
                }
                Ok(Object(fields))
            }
        }

        deserializer.deserialize_map(ObjectVisitor)
    }
}
