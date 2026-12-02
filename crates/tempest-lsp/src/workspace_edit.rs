//! Workspace edits in protocol order, before any document or filesystem access.
use crate::{rpc::Error, sync::Range};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceEdit {
    pub operations: Vec<Operation>,
    pub annotations: HashMap<String, Annotation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Edit {
        uri: String,
        version: Option<i32>,
        edits: Vec<TextEdit>,
    },
    Create {
        uri: String,
        overwrite: bool,
        ignore_if_exists: bool,
    },
    Rename {
        old_uri: String,
        new_uri: String,
        overwrite: bool,
        ignore_if_exists: bool,
    },
    Delete {
        uri: String,
    },
    AnnotatedResource {
        operation: Box<Operation>,
        annotation_id: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
    #[serde(rename = "annotationId")]
    pub annotation: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Annotation {
    pub label: String,
    #[serde(default)]
    pub needs_confirmation: bool,
    pub description: Option<String>,
}

#[derive(Deserialize)]
struct Document {
    uri: String,
    version: Option<i32>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteOptions {
    #[serde(default)]
    overwrite: bool,
    #[serde(default)]
    ignore_if_exists: bool,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum ResourceOperation {
    Create {
        uri: String,
        #[serde(default)]
        options: WriteOptions,
    },
    Rename {
        old_uri: String,
        new_uri: String,
        #[serde(default)]
        options: WriteOptions,
    },
    // Tempest does not advertise or apply deletion. Preserve its target for conflict reporting.
    Delete {
        uri: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentEdit {
    text_document: Document,
    edits: Vec<TextEdit>,
}

pub fn parse(value: &Value) -> Result<WorkspaceEdit, Error> {
    let fields = value
        .as_object()
        .ok_or_else(|| Error::Protocol("workspace edit must be an object".into()))?;
    let operations = if let Some(changes) = fields.get("documentChanges") {
        changes
            .as_array()
            .ok_or_else(|| Error::Protocol("documentChanges must be an array".into()))?
            .iter()
            .map(operation)
            .collect::<Result<Vec<_>, _>>()?
    } else if let Some(changes) = fields.get("changes") {
        let changes = BTreeMap::<String, Vec<TextEdit>>::deserialize(changes).map_err(protocol)?;
        changes
            .into_iter()
            .map(|(uri, edits)| Operation::Edit {
                uri,
                version: None,
                edits,
            })
            .collect()
    } else {
        Vec::new()
    };
    for operation in &operations {
        if let Operation::Edit { edits, .. } = operation
            && edits.iter().any(|edit| {
                let Range { start, end } = edit.range;
                (start.line, start.character) > (end.line, end.character)
            })
        {
            return Err(Error::Protocol(
                "workspace edit range ends before its start".into(),
            ));
        }
    }
    let annotations = fields
        .get("changeAnnotations")
        .map(HashMap::deserialize)
        .transpose()
        .map_err(protocol)?
        .unwrap_or_default();
    Ok(WorkspaceEdit {
        operations,
        annotations,
    })
}

fn operation(value: &Value) -> Result<Operation, Error> {
    if !value.is_object() {
        return Err(Error::Protocol("document change must be an object".into()));
    }
    if value.get("kind").is_none() {
        let edit = DocumentEdit::deserialize(value).map_err(protocol)?;
        return Ok(Operation::Edit {
            uri: edit.text_document.uri,
            version: edit.text_document.version,
            edits: edit.edits,
        });
    }
    let operation = match ResourceOperation::deserialize(value).map_err(protocol)? {
        ResourceOperation::Create { uri, options } => Operation::Create {
            uri,
            overwrite: options.overwrite,
            ignore_if_exists: options.ignore_if_exists,
        },
        ResourceOperation::Rename {
            old_uri,
            new_uri,
            options,
        } => Operation::Rename {
            old_uri,
            new_uri,
            overwrite: options.overwrite,
            ignore_if_exists: options.ignore_if_exists,
        },
        ResourceOperation::Delete { uri } => Operation::Delete { uri },
    };
    match value.get("annotationId") {
        Some(id) => Ok(Operation::AnnotatedResource {
            annotation_id: String::deserialize(id).map_err(protocol)?,
            operation: Box::new(operation),
        }),
        None => Ok(operation),
    }
}

fn protocol(error: serde_json::Error) -> Error {
    Error::Protocol(format!("invalid workspace edit: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn replacement() -> Value {
        json!({"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},"newText":"ế"})
    }

    #[test]
    fn changes_map_produces_unversioned_uri_edits() {
        let edit = parse(&json!({"changes":{"file:///a.ts":[replacement()]}})).unwrap();
        assert_eq!(
            edit.operations,
            [Operation::Edit {
                uri: "file:///a.ts".into(),
                version: None,
                edits: vec![TextEdit::deserialize(&replacement()).unwrap()],
            }]
        );
    }

    #[test]
    fn document_changes_keep_order_and_both_version_shapes() {
        let edit = parse(&json!({"documentChanges":[
            {"textDocument":{"uri":"file:///z.ts","version":7},"edits":[replacement()]},
            {"textDocument":{"uri":"file:///a.ts","version":null},"edits":[]}
        ]}))
        .unwrap();
        assert!(matches!(edit.operations.as_slice(), [
            Operation::Edit { uri: first, version: Some(7), .. },
            Operation::Edit { uri: second, version: None, .. },
        ] if first == "file:///z.ts" && second == "file:///a.ts"));
    }

    #[test]
    fn document_changes_win_even_when_they_are_empty() {
        let edit = parse(&json!({"changes":{"file:///a.ts":[replacement()]},"documentChanges":[]}))
            .unwrap();
        assert!(edit.operations.is_empty());
    }

    #[test]
    fn annotated_edits_keep_their_annotation_and_confirmation() {
        let mut replacement = replacement();
        replacement["annotationId"] = json!("confirm");
        let edit = parse(&json!({
            "documentChanges":[{"textDocument":{"uri":"file:///a.ts","version":1},"edits":[replacement]}],
            "changeAnnotations":{"confirm":{"label":"Change API","needsConfirmation":true,"description":"Public name"}}
        })).unwrap();
        assert!(
            matches!(&edit.operations[0], Operation::Edit { edits, .. } if edits[0].annotation.as_deref() == Some("confirm"))
        );
        assert_eq!(
            edit.annotations["confirm"],
            Annotation {
                label: "Change API".into(),
                needs_confirmation: true,
                description: Some("Public name".into())
            }
        );
    }

    #[test]
    fn resource_operations_keep_order_and_create_rename_options() {
        let edit = parse(&json!({"documentChanges":[
            {"kind":"create","uri":"file:///a.ts","options":{"overwrite":true}},
            {"kind":"rename","oldUri":"file:///a.ts","newUri":"file:///b.ts","options":{"ignoreIfExists":true}},
            {"kind":"delete","uri":"file:///b.ts","options":{"recursive":true,"ignoreIfNotExists":true}},
            {"kind":"create","uri":"file:///c.ts"}
        ]})).unwrap();
        assert_eq!(
            edit.operations,
            [
                Operation::Create {
                    uri: "file:///a.ts".into(),
                    overwrite: true,
                    ignore_if_exists: false
                },
                Operation::Rename {
                    old_uri: "file:///a.ts".into(),
                    new_uri: "file:///b.ts".into(),
                    overwrite: false,
                    ignore_if_exists: true
                },
                Operation::Delete {
                    uri: "file:///b.ts".into()
                },
                Operation::Create {
                    uri: "file:///c.ts".into(),
                    overwrite: false,
                    ignore_if_exists: false
                },
            ]
        );
    }

    #[test]
    fn malformed_edits_fail_the_whole_response() {
        let mut backwards = replacement();
        backwards["range"]["start"]["character"] = json!(3);
        for value in [
            json!([]),
            json!({"changes":{"file:///a.ts":[{}]}}),
            json!({"changes":{"file:///a.ts":[backwards]}}),
            json!({"documentChanges":[{"kind":"rename","oldUri":"file:///a.ts"}]}),
            json!({"documentChanges":null,"changes":{}}),
        ] {
            assert!(matches!(parse(&value), Err(Error::Protocol(_))), "{value}");
        }
    }
}

/// Encode an absolute path for a create operation, before the destination exists.
pub fn new_file_uri(path: &std::path::Path) -> Result<String, Error> {
    url::Url::from_file_path(path)
        .map(String::from)
        .map_err(|_| Error::Protocol("file path is not absolute".into()))
}
