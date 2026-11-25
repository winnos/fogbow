use std::{
    collections::HashSet,
    fmt,
    io::{self, BufRead, Bytes, Write},
};

use base64::{Engine, engine::general_purpose::STANDARD};

use crate::Value;

#[derive(Debug)]
pub enum CsvError {
    Io(io::Error),
    MissingHeader,
    NullColumnName,
    DuplicateColumn,
    FieldCount { expected: usize, actual: usize },
    InvalidUtf8,
    MalformedRecord,
    UnterminatedQuote,
}

impl fmt::Display for CsvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::MissingHeader => f.write_str("CSV needs a header row"),
            Self::NullColumnName => f.write_str("CSV column names cannot be NULL"),
            Self::DuplicateColumn => f.write_str("CSV column names must be unique"),
            Self::FieldCount { expected, actual } => {
                write!(f, "CSV row has {actual} fields, expected {expected}")
            }
            Self::InvalidUtf8 => f.write_str("CSV contains invalid UTF-8"),
            Self::MalformedRecord => f.write_str("Malformed CSV record"),
            Self::UnterminatedQuote => f.write_str("Unterminated quoted CSV field"),
        }
    }
}

impl std::error::Error for CsvError {}

impl From<io::Error> for CsvError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Reads UTF-8 CSV with a header. An unquoted empty field represents NULL.
#[derive(Debug)]
pub struct CsvReader<R> {
    columns: Vec<String>,
    input: Bytes<R>,
}

impl<R: BufRead> CsvReader<R> {
    pub fn new(input: R) -> Result<Self, CsvError> {
        let mut input = input.bytes();
        let mut prefix = Vec::new();
        if let Some(first) = input.next().transpose()? {
            prefix.push(first);
            if first == 0xef {
                for byte in input.by_ref().take(2) {
                    prefix.push(byte?);
                }
                if prefix == [0xef, 0xbb, 0xbf] {
                    prefix.clear();
                }
            }
        }
        let mut header = prefix.into_iter().map(Ok).chain(input.by_ref());
        let columns = read_record(&mut header)?
            .ok_or(CsvError::MissingHeader)?
            .into_iter()
            .map(|name| name.ok_or(CsvError::NullColumnName))
            .collect::<Result<Vec<_>, _>>()?;
        validate_header(&columns)?;
        Ok(Self { columns, input })
    }

    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// Read one data row. A quoted empty string stays distinct from NULL.
    pub fn read_row(&mut self) -> Result<Option<Vec<Option<String>>>, CsvError> {
        let row = read_record(&mut self.input)?;
        if let Some(row) = &row {
            check_width(self.columns.len(), row.len())?;
        }
        Ok(row)
    }
}

/// Writes one UTF-8 CSV record at a time using CRLF record terminators.
#[derive(Debug)]
pub struct CsvWriter<W> {
    output: W,
    width: usize,
}

impl<W: Write> CsvWriter<W> {
    pub fn new(mut output: W, columns: &[String]) -> Result<Self, CsvError> {
        validate_header(columns)?;
        for (index, name) in columns.iter().enumerate() {
            separator(&mut output, index)?;
            write_field(&mut output, name)?;
        }
        output.write_all(b"\r\n")?;
        Ok(Self {
            output,
            width: columns.len(),
        })
    }

    pub fn write_row(&mut self, row: &[Value]) -> Result<(), CsvError> {
        check_width(self.width, row.len())?;
        for (index, value) in row.iter().enumerate() {
            separator(&mut self.output, index)?;
            match value {
                Value::Null => {}
                Value::Int(value) => write!(self.output, "{value}")?,
                Value::Real(value) => write!(self.output, "{value}")?,
                Value::Text(value) => write_field(&mut self.output, value)?,
                Value::Bytes(value) => write_field(&mut self.output, &STANDARD.encode(value))?,
            }
        }
        self.output.write_all(b"\r\n")?;
        Ok(())
    }
}

fn check_width(expected: usize, actual: usize) -> Result<(), CsvError> {
    if expected != actual {
        return Err(CsvError::FieldCount { expected, actual });
    }
    Ok(())
}

fn validate_header(columns: &[String]) -> Result<(), CsvError> {
    if columns.is_empty() {
        return Err(CsvError::MissingHeader);
    }
    let mut seen = HashSet::new();
    if columns.iter().any(|column| !seen.insert(column)) {
        return Err(CsvError::DuplicateColumn);
    }
    Ok(())
}

fn separator(output: &mut impl Write, index: usize) -> io::Result<()> {
    if index != 0 {
        output.write_all(b",")?;
    }
    Ok(())
}

fn write_field(output: &mut impl Write, field: &str) -> io::Result<()> {
    let quoted = field.is_empty()
        || field.starts_with(' ')
        || field.ends_with(' ')
        || field.contains([',', '"', '\r', '\n']);
    if !quoted {
        return output.write_all(field.as_bytes());
    }
    output.write_all(b"\"")?;
    for (index, part) in field.split('"').enumerate() {
        if index != 0 {
            output.write_all(b"\"\"")?;
        }
        output.write_all(part.as_bytes())?;
    }
    output.write_all(b"\"")
}

fn read_record(
    input: &mut impl Iterator<Item = io::Result<u8>>,
) -> Result<Option<Vec<Option<String>>>, CsvError> {
    let mut start = input.next().transpose()?;
    // EOF between records ends the file. A bare record terminator is a NULL row.
    if start.is_none() {
        return Ok(None);
    }
    let mut row = Vec::new();
    loop {
        let (field, end) = if start == Some(b'"') {
            let (field, end) = read_quoted(input)?;
            (Some(field), end)
        } else {
            let mut unquoted = Vec::new();
            let mut end = start;
            while let Some(byte) = end {
                match byte {
                    b',' | b'\r' | b'\n' => break,
                    b'"' => return Err(CsvError::MalformedRecord),
                    _ => unquoted.push(byte),
                }
                end = input.next().transpose()?;
            }
            ((!unquoted.is_empty()).then_some(unquoted), end)
        };
        row.push(
            field
                .map(String::from_utf8)
                .transpose()
                .map_err(|_| CsvError::InvalidUtf8)?,
        );
        match end {
            Some(b',') => start = input.next().transpose()?,
            None | Some(b'\n') => return Ok(Some(row)),
            Some(b'\r') if input.next().transpose()? == Some(b'\n') => return Ok(Some(row)),
            _ => return Err(CsvError::MalformedRecord),
        }
    }
}

fn read_quoted(
    input: &mut impl Iterator<Item = io::Result<u8>>,
) -> Result<(Vec<u8>, Option<u8>), CsvError> {
    let mut field = Vec::new();
    while let Some(byte) = input.next().transpose()? {
        if byte == b'"' {
            let end = input.next().transpose()?;
            if end != Some(b'"') {
                return Ok((field, end));
            }
        }
        field.push(byte);
    }
    Err(CsvError::UnterminatedQuote)
}
