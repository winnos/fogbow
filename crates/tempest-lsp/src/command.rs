//! Workspace commands and the single supported tsserver request.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
    workspace_edit::{Operation, TextEdit, WorkspaceEdit},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Command {
    pub title: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<Value>>,
}

pub async fn execute(connection: Connection, command: &Command) -> Result<Value, Error> {
    // The tsserver escape hatch is callable only through get_edits_for_refactor.
    if command.command == "typescript.tsserverRequest" {
        return Err(Error::Unsupported);
    }
    let mut params = json!({"command":command.command});
    if let Some(arguments) = &command.arguments {
        params["arguments"] = json!(arguments);
    }
    connection
        .router
        .request("workspace/executeCommand", params)
        .await
}

/// An opaque, validated getEditsForRefactor argument. Preserve the server's entire object.
#[derive(Clone, Debug)]
pub struct RefactorArgs(Value);

impl RefactorArgs {
    pub fn parse(value: &Value) -> Result<Self, Error> {
        let text = |key| value[key].as_str().is_some_and(|text| !text.is_empty());
        let one_based = |key| value[key].as_u64().is_some_and(|number| number > 0);
        if !["file", "refactor", "action"].into_iter().all(text)
            || !one_based("startLine")
            || !one_based("startOffset")
            || (value.get("endLine").is_some() || value.get("endOffset").is_some())
                && !(one_based("endLine") && one_based("endOffset"))
        {
            return Err(Error::Protocol(
                "invalid getEditsForRefactor arguments".into(),
            ));
        }
        Ok(Self(value.clone()))
    }
}

pub async fn get_edits_for_refactor(
    connection: Connection,
    args: &RefactorArgs,
) -> Result<Value, Error> {
    connection.router.request(
        "workspace/executeCommand",
        json!({"command":"typescript.tsserverRequest","arguments":["getEditsForRefactor",args.0]}),
    ).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefactorEditInfo {
    #[serde(default)]
    edits: Vec<FileEdits>,
    rename_filename: Option<PathBuf>,
    rename_location: Option<OneBasedPosition>,
    not_applicable_reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileEdits {
    file_name: PathBuf,
    text_changes: Vec<RefactorTextChange>,
    is_new_file: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefactorTextChange {
    start: OneBasedPosition,
    end: OneBasedPosition,
    new_text: String,
}

#[derive(Deserialize)]
struct OneBasedPosition {
    line: usize,
    offset: usize,
}

impl OneBasedPosition {
    fn utf16(self) -> Result<Position, Error> {
        let invalid = || Error::Protocol("expected a one-based tsserver position".into());
        Ok(Position {
            line: self.line.checked_sub(1).ok_or_else(invalid)?,
            character: self.offset.checked_sub(1).ok_or_else(invalid)?,
        })
    }
}

/// Convert tsserver's UTF-16 positions independently of the negotiated LSP encoding.
/// The caller supplies the URI mapping for existing files.
pub(crate) fn convert_refactor_edit(
    response: &Value,
    uri: &str,
    existing_file_uri: impl Fn(&Path) -> Result<String, Error>,
) -> Result<(WorkspaceEdit, Option<Position>), Error> {
    let body = if response.get("type").is_some()
        || response.get("success").is_some()
        || response.get("body").is_some()
    {
        if response["type"] != "response"
            || response["success"] != true
            || response
                .get("command")
                .is_some_and(|name| name != "getEditsForRefactor")
            || response.get("edits").is_some()
        {
            return Err(Error::Protocol("invalid tsserver refactor response".into()));
        }
        &response["body"]
    } else {
        response
    };
    let info = RefactorEditInfo::deserialize(body)
        .map_err(|error| Error::Protocol(format!("invalid tsserver refactor edit: {error}")))?;
    if let Some(reason) = info.not_applicable_reason {
        return Err(Error::Protocol(reason));
    }
    if info.edits.is_empty() {
        return Err(Error::Protocol(NO_REFACTOR_EDITS.into()));
    }

    let mut edit = WorkspaceEdit::default();
    for file in info.edits {
        if !file.file_name.is_absolute()
            || file
                .file_name
                .components()
                .any(|part| part == Component::ParentDir)
            || file.text_changes.is_empty()
        {
            return Err(Error::Protocol(
                "invalid tsserver refactor file edits".into(),
            ));
        }
        // The tsserver protocol can omit isNewFile even for new targets.
        let existing = existing_file_uri(&file.file_name);
        let create = file.is_new_file.unwrap_or_else(|| {
            existing.is_err()
                && fs::symlink_metadata(&file.file_name)
                    .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        });
        let uri = if create {
            Url::from_file_path(&file.file_name)
                .map(String::from)
                .map_err(|_| Error::Protocol("invalid tsserver refactor destination".into()))?
        } else {
            existing?
        };
        let mut edits = Vec::with_capacity(file.text_changes.len());
        for change in file.text_changes {
            // The pinned server reports (0, 0) for both ends in a new file.
            let (start, end) = if create
                && matches!(
                    (&change.start, &change.end),
                    (
                        OneBasedPosition { line: 0, offset: 0 },
                        OneBasedPosition { line: 0, offset: 0 }
                    )
                ) {
                let start = Position {
                    line: 0,
                    character: 0,
                };
                (start, start)
            } else {
                (change.start.utf16()?, change.end.utf16()?)
            };
            if (start.line, start.character) > (end.line, end.character) {
                return Err(Error::Protocol(
                    "tsserver refactor range ends before its start".into(),
                ));
            }
            if create && ((start.line, start.character) != (0, 0) || start != end) {
                return Err(Error::Protocol(
                    "expected insertion into an empty refactor file".into(),
                ));
            }
            edits.push(TextEdit {
                range: Range { start, end },
                new_text: change.new_text,
                annotation: None,
            });
        }
        if create {
            edit.operations.push(Operation::Create {
                uri: uri.clone(),
                overwrite: false,
                ignore_if_exists: false,
            });
        }
        edit.operations.push(Operation::Edit {
            uri,
            version: None,
            edits,
        });
    }

    let rename = match (info.rename_filename, info.rename_location) {
        (None, None) => None,
        (Some(file), Some(location)) if file.is_absolute() && existing_file_uri(&file)? == uri => {
            Some(location.utf16()?)
        }
        _ => {
            return Err(Error::Protocol(
                "invalid tsserver refactor rename target".into(),
            ));
        }
    };
    Ok((edit, rename))
}

pub const NO_REFACTOR_EDITS: &str = "tsserver returned no refactor edits";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        rpc::exchange,
        test_support::Step::{Expect, Send},
    };

    #[test]
    fn refactor_arguments_are_verbatim_and_the_response_stays_raw() {
        let value = json!({
            "file":"/tmp/tiếng text.ts","startLine":1,"startOffset":2,"endLine":3,"endOffset":4,
            "refactor":"Extract Symbol","action":"constant_scope_0","extension":{"version":7}
        });
        let args = RefactorArgs::parse(&value).unwrap();
        let raw = json!({"type":"response","success":true,"body":{"edits":[],"extension":[1,2]}});
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"workspace/executeCommand","params":{
                        "command":"typescript.tsserverRequest","arguments":["getEditsForRefactor",value]
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":raw})),
            ],
            async move |connection| {
                assert_eq!(
                    get_edits_for_refactor(connection, &args).await.unwrap(),
                    raw
                );
            },
        );
    }

    #[test]
    fn generic_execute_cannot_send_an_arbitrary_tsserver_request() {
        exchange(
            vec![
                Expect(
                    json!({"jsonrpc":"2.0","id":1,"method":"workspace/executeCommand","params":{
                        "command":"example.command","arguments":[{"nested":[4]}]
                    }}),
                ),
                Send(json!({"jsonrpc":"2.0","id":1,"result":"complete"})),
            ],
            async move |connection| {
                assert_eq!(
                    execute(
                        connection.clone(),
                        &Command {
                            title: "Unsupported".into(),
                            command: "typescript.tsserverRequest".into(),
                            arguments: Some(vec![json!("arbitrary")]),
                        }
                    )
                    .await,
                    Err(Error::Unsupported)
                );
                assert_eq!(
                    execute(
                        connection,
                        &Command {
                            title: "Supported".into(),
                            command: "example.command".into(),
                            arguments: Some(vec![json!({"nested":[4]})]),
                        }
                    )
                    .await
                    .unwrap(),
                    "complete"
                );
            },
        );
    }

    #[test]
    fn malformed_refactor_arguments_are_rejected_before_a_request() {
        for value in [
            json!("arbitrary"),
            json!({"file":"/tmp/a.ts","startLine":0,"startOffset":2,"refactor":"Extract Symbol","action":"constant_scope_0"}),
            json!({"file":"/tmp/a.ts","startLine":1,"startOffset":2,"endLine":4,"refactor":"Extract Symbol","action":"constant_scope_0"}),
        ] {
            assert!(matches!(
                RefactorArgs::parse(&value),
                Err(Error::Protocol(_))
            ));
        }
    }

    fn edit_body(path: &Path) -> Value {
        json!({"edits":[{"fileName":path,"textChanges":[{
            "start":{"line":1,"offset":11},"end":{"line":1,"offset":14},"newText":"local"
        }]}]})
    }

    #[test]
    fn converter_keeps_utf16_offsets_and_percent_encodes_the_file_uri() {
        use crate::lifecycle::Encoding;
        use tempest_text::Buffer;

        let path = Path::new("/project/tiếng text.ts");
        let uri = "file:///project/ti%E1%BA%BFng%20text.ts";
        let body = edit_body(path);
        let (edit, rename) = convert_refactor_edit(&body, uri, |path| {
            Ok(url::Url::from_file_path(path).unwrap().into())
        })
        .unwrap();
        assert_eq!(rename, None);
        assert!(edit.annotations.is_empty());
        let [
            Operation::Edit {
                uri: target,
                version: None,
                edits,
            },
        ] = edit.operations.as_slice()
        else {
            panic!("expected an unversioned edit: {edit:?}");
        };
        assert_eq!(target, uri);
        let [change] = edits.as_slice() else {
            panic!("expected one replacement: {edits:?}");
        };
        let text = "\"tiếng 😀\"a+b;";
        let buffer = Buffer::new(text);
        let start = Encoding::Utf16.byte(&buffer, change.range.start);
        let end = Encoding::Utf16.byte(&buffer, change.range.end);
        assert_eq!(&text[start..end], "a+b");
        assert_ne!(Encoding::Utf8.byte(&buffer, change.range.start), start);
        assert_eq!(change.new_text, "local");
        assert_eq!(change.annotation, None);
    }

    #[test]
    fn converter_accepts_the_body_and_envelope_and_keeps_the_post_edit_rename() {
        let path = Path::new("/project/main.ts");
        let uri = "file:///project/main.ts";
        let mut body = edit_body(path);
        body["renameFilename"] = json!(path);
        body["renameLocation"] = json!({"line":2,"offset":4});
        let envelope = json!({
            "type":"response","command":"getEditsForRefactor","success":true,"body":body
        });
        let file_uri = |_: &Path| Ok(uri.into());
        let bare = convert_refactor_edit(&body, uri, file_uri).unwrap();
        assert_eq!(
            convert_refactor_edit(&envelope, uri, file_uri).unwrap(),
            bare
        );
        assert_eq!(
            bare.1,
            Some(Position {
                line: 1,
                character: 3
            })
        );
        assert!(matches!(
            convert_refactor_edit(&body, "file:///project/other.ts", file_uri),
            Err(Error::Protocol(_))
        ));
    }

    #[test]
    fn converter_rejects_a_missing_file_without_returning_partial_edits() {
        let folder = tempfile::tempdir().unwrap();
        let existing = folder.path().join("existing.ts");
        let missing = folder.path().join("missing.ts");
        std::fs::write(&existing, "").unwrap();
        let uri = crate::sync::path_to_uri(&existing).unwrap();
        let mut body = edit_body(&existing);
        body["edits"]
            .as_array_mut()
            .unwrap()
            .push(edit_body(&missing)["edits"][0].clone());
        assert!(convert_refactor_edit(&body, &uri, |path| crate::sync::path_to_uri(path)).is_err());
    }

    #[test]
    fn converter_rejects_empty_malformed_and_new_file_edits() {
        let body = edit_body(Path::new("/project/main.ts"));
        let mut zero = body.clone();
        zero["edits"][0]["textChanges"][0]["start"]["offset"] = json!(0);
        let mut backwards = body.clone();
        backwards["edits"][0]["textChanges"][0]["end"]["offset"] = json!(9);
        let mut creates_file = body.clone();
        creates_file["edits"][0]["isNewFile"] = json!(true);
        let mut alone = body.clone();
        alone["renameLocation"] = json!({"line":2,"offset":4});
        for response in [
            Value::Null,
            json!({"edits":[]}),
            json!({"edits":"x"}),
            json!({"edits":[{"fileName":"/project/main.ts","textChanges":[]}]}),
            json!({"type":"response","success":false,"body":body}),
            json!({"type":"response","success":true,"command":"other","body":body}),
            json!({"body":body}),
            zero,
            backwards,
            creates_file,
            alone,
        ] {
            assert!(
                matches!(
                    convert_refactor_edit(&response, "", |_| Ok("file:///project/main.ts".into())),
                    Err(Error::Protocol(_))
                ),
                "{response}"
            );
        }
    }
}
