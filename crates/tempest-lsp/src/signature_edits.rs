//! TypeScript queries for declarations already in the project but not open in LSP.
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    definition::Location,
    lifecycle::Connection,
    references::{Reference, from_locations},
    rpc::Error,
    sync::{Position, Range, path_to_uri},
};

const COMMAND: &str = "typescript.tsserverRequest";

async fn request(
    connection: Connection,
    operation: &str,
    path: &Path,
    position: Position,
) -> Result<Value, Error> {
    if !path.is_absolute()
        || !connection
            .capabilities
            .execute_commands
            .iter()
            .any(|command| command == COMMAND)
    {
        return Err(Error::Unsupported);
    }
    let response = connection
        .router
        .request(
            "workspace/executeCommand",
            json!({"command": COMMAND, "arguments": [operation, {
                "file": path,
                "line": position.line + 1,
                "offset": position.character + 1,
            }]}),
        )
        .await?;
    if response["type"] != "response" {
        return Err(Error::Protocol(format!(
            "Invalid TypeScript {operation} response"
        )));
    }
    if response["success"] != true {
        let reason = response["message"].as_str().unwrap_or("Request failed");
        if operation == "implementation" && reason == "No content available." {
            return Ok(Value::Null);
        }
        return Err(Error::Protocol(format!("TypeScript {operation}: {reason}")));
    }
    Ok(response["body"].clone())
}

#[derive(Deserialize)]
struct TsPosition {
    line: usize,
    offset: usize,
}

impl TsPosition {
    fn zero_based(&self) -> Result<Position, Error> {
        let invalid = || Error::Protocol("TypeScript returned a zero-based source position".into());
        Ok(Position {
            line: self.line.checked_sub(1).ok_or_else(invalid)?,
            character: self.offset.checked_sub(1).ok_or_else(invalid)?,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileSpan {
    file: PathBuf,
    start: TsPosition,
    end: TsPosition,
    #[serde(default)]
    is_definition: bool,
}

impl FileSpan {
    fn location(self) -> Result<Location, Error> {
        Ok(Location {
            uri: path_to_uri(self.file)?,
            range: Range {
                start: self.start.zero_based()?,
                end: self.end.zero_based()?,
            },
        })
    }
}

pub async fn references(
    connection: Connection,
    path: &Path,
    position: Position,
) -> Result<Vec<Reference>, Error> {
    #[derive(Deserialize)]
    struct References {
        refs: Vec<FileSpan>,
    }
    let response = request(connection, "references", path, position).await?;
    let body: References = serde_json::from_value(response)
        .map_err(|error| Error::Protocol(format!("Invalid TypeScript references: {error}")))?;
    let locations = body
        .refs
        .into_iter()
        .filter(|span| !span.is_definition)
        .map(FileSpan::location)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(from_locations(&locations))
}

pub async fn implementations(
    connection: Connection,
    path: &Path,
    position: Position,
) -> Result<Vec<Location>, Error> {
    let response = request(connection, "implementation", path, position).await?;
    let spans: Option<Vec<FileSpan>> = serde_json::from_value(response)
        .map_err(|error| Error::Protocol(format!("Invalid TypeScript implementations: {error}")))?;
    spans
        .into_iter()
        .flatten()
        .map(FileSpan::location)
        .collect()
}
