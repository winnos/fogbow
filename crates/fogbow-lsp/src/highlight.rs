//! Same-document symbol references and their read/write roles.
use crate::{
    lifecycle::Connection,
    rpc::Error,
    sync::{Position, Range},
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Read,
    Write,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Highlight {
    pub range: Range,
    pub kind: Kind,
}
#[derive(Deserialize)]
struct Wire {
    range: Range,
    kind: Option<u32>,
}
pub async fn request(
    connection: Connection,
    uri: String,
    position: Position,
) -> Result<Vec<Highlight>, Error> {
    if !connection.capabilities.document_highlight {
        return Err(Error::Unsupported);
    }
    let value = connection
        .router
        .request(
            "textDocument/documentHighlight",
            json!({"textDocument":{"uri":uri},"position":position}),
        )
        .await?;
    if value == Value::Null {
        return Ok(Vec::new());
    }
    let values: Vec<Wire> =
        serde_json::from_value(value).map_err(|e| Error::Protocol(e.to_string()))?;
    values
        .into_iter()
        .map(|wire| {
            Ok(Highlight {
                range: wire.range,
                kind: match wire.kind {
                    None | Some(1) => Kind::Text,
                    Some(2) => Kind::Read,
                    Some(3) => Kind::Write,
                    _ => return Err(Error::Protocol("unknown highlight kind".into())),
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lifecycle::Encoding,
        locations::tests::{answer, params, position, range, run},
    };
    #[test]
    fn highlight_without_a_kind_is_text() {
        run(async {
            let actual = answer(Encoding::Utf16, json!([{"range":range(0)},{"range":range(1),"kind":1},{"range":range(2),"kind":2},{"range":range(3),"kind":3}]), "textDocument/documentHighlight", params(), |connection| request(connection, "file:///source.ts".into(), position())).await.unwrap();
            assert_eq!(
                actual
                    .iter()
                    .map(|highlight| highlight.kind)
                    .collect::<Vec<_>>(),
                [Kind::Text, Kind::Text, Kind::Read, Kind::Write]
            );
            for (index, highlight) in actual.iter().enumerate() {
                assert_eq!(
                    highlight.range,
                    serde_json::from_value(range(index)).unwrap()
                );
            }
            for response in [Value::Null, json!([])] {
                assert!(
                    answer(
                        Encoding::Utf16,
                        response,
                        "textDocument/documentHighlight",
                        params(),
                        |connection| request(connection, "file:///source.ts".into(), position())
                    )
                    .await
                    .unwrap()
                    .is_empty()
                );
            }
        });
    }
}
