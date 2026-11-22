use super::*;
use crate::{rpc::Router, test_support::FakeServer};
use std::{future::Future, time::Duration};
use tempest_text::{Change, EditKind, SelectionSet, Transaction, UndoHistory};

fn run(future: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(3), future)
                .await
                .expect("sync test timed out");
        });
}
fn connection(encoding: Encoding, generation: u64) -> (Connection, FakeServer) {
    let (client, peer) = FakeServer::pair();
    let (reader, writer) = tokio::io::split(client);
    let (router, _) = Router::start(reader, writer, None);
    (
        Connection {
            router,
            capabilities: std::sync::Arc::default(),
            encoding,
            generation,
            process_id: 0,
        },
        peer,
    )
}
fn document() -> (tempfile::TempDir, DocumentKey) {
    let dir = tempfile::Builder::new()
        .prefix("Dự án thử sync ")
        .tempdir()
        .unwrap();
    let path = dir.path().join("tiếng % #?.ts");
    std::fs::write(&path, "").unwrap();
    let key = DocumentKey::new(path).unwrap();
    (dir, key)
}
fn apply(buffer: &mut Buffer, changes: Vec<Change>) -> AppliedTransaction {
    Transaction::new(changes, SelectionSet::caret(0), SelectionSet::caret(0))
        .apply(buffer, &mut SelectionSet::caret(0))
        .unwrap()
}
async fn receive(peer: &mut FakeServer, method: &str) -> Value {
    let message = peer.receive().await.unwrap().unwrap();
    assert_eq!(message["method"], method);
    message["params"].clone()
}
fn replay(text: &mut String, params: &Value, encoding: Encoding) {
    for change in params["contentChanges"].as_array().unwrap() {
        let buffer = Buffer::new(text);
        let range: Range = serde_json::from_value(change["range"].clone()).unwrap();
        let start = encoding.byte(&buffer, range.start);
        let end = encoding.byte(&buffer, range.end);
        text.replace_range(start..end, change["text"].as_str().unwrap());
    }
}
#[test]
fn uri_roundtrip_spaces_vietnamese_nfc_nfd_symlink() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    for name in ["Dự án tiếng é #?%.ts", "Dự án tiếng é #?%.ts"] {
        let path = dir.path().join(name);
        std::fs::write(&path, "").unwrap();
        let key = DocumentKey::new(&path).unwrap();
        let uri = path_to_uri(&path).unwrap();
        assert!(uri.contains("%20"));
        assert!(uri.contains("%23"));
        assert!(uri.contains("%25"));
        assert!(uri.contains("%3F"));
        assert!(!uri.contains('ế'));
        assert_eq!(uri_to_key(&uri).unwrap(), key);
        let alias = dir.path().join("alias.ts");
        symlink(&path, &alias).unwrap();
        assert_eq!(path_to_uri(&alias).unwrap(), uri);
        std::fs::remove_file(alias).unwrap();
    }
    for uri in [
        "https://example.com/a.ts",
        "file://remote/a.ts",
        "file:///missing#a",
        "file:///missing?q",
    ] {
        assert!(uri_to_key(uri).is_err(), "{uri}");
    }
}
#[test]
fn did_change_ranges_match_transaction_with_multibyte_text() {
    for encoding in [Encoding::Utf8, Encoding::Utf16] {
        let mut buffer = Buffer::new("a😀tiếng\nx");
        let record = apply(&mut buffer, vec![Change::new(1..5, "é")]);
        let (after, changes) = content_changes(&record, encoding).unwrap();
        let end = if encoding == Encoding::Utf8 { 5 } else { 3 };
        assert_eq!(changes,json!([{"range":{"start":{"line":0,"character":1},"end":{"line":0,"character":end}},"text":"é"}]).as_array().unwrap().clone());
        assert_eq!(after.to_string(), buffer.to_string());
    }
}
#[test]
fn multi_change_transaction_produces_sequentially_valid_changes() {
    run(async {
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            let (_dir, key) = document();
            let mut buffer = Buffer::new("a😀\nbé\nconst after = 'a longer untouched tail';\n");
            let mut text = buffer.to_string();
            let (conn, mut peer) = connection(encoding, 1);
            let mut docs = Documents::new(ServerId(3));
            docs.ready(conn).await.unwrap();
            docs.open(key.clone(), "typescript", buffer.clone())
                .await
                .unwrap();
            receive(&mut peer, "textDocument/didOpen").await;
            let record = apply(
                &mut buffer,
                vec![
                    Change::new(0..0, "// tiếng 😀\n"),
                    Change::new(6..9, "new\nline"),
                ],
            );
            docs.change(&key, &record).await.unwrap();
            let params = receive(&mut peer, "textDocument/didChange").await;
            assert_eq!(
                params["contentChanges"][1]["range"]["start"],
                json!({"line":2,"character":0})
            );
            replay(&mut text, &params, encoding);
            assert_eq!(text, buffer.to_string());
            assert_eq!(docs.buffer(&key).unwrap().to_string(), text);
        }
    });
}
#[test]
fn versions_strictly_increase() {
    run(async {
        let (_dir, key) = document();
        let mut docs = Documents::new(ServerId(1));
        let mut buffer = Buffer::new("a");
        let mut versions = vec![
            docs.open(key.clone(), "typescript", buffer.clone())
                .await
                .unwrap(),
        ];
        for _ in 0..3 {
            let record = apply(&mut buffer, vec![Change::new(0..0, "x")]);
            versions.push(docs.change(&key, &record).await.unwrap());
        }
        let (conn, mut peer) = connection(Encoding::Utf16, 1);
        docs.ready(conn).await.unwrap();
        versions.push(
            receive(&mut peer, "textDocument/didOpen").await["textDocument"]["version"]
                .as_i64()
                .unwrap() as i32,
        );
        docs.close(&key).await.unwrap();
        receive(&mut peer, "textDocument/didClose").await;
        versions.push(docs.open(key.clone(), "typescript", buffer).await.unwrap());
        receive(&mut peer, "textDocument/didOpen").await;
        assert!(versions.windows(2).all(|v| v[1] > v[0]), "{versions:?}");
    });
}
#[test]
fn did_open_save_close_carry_uri_and_language_id() {
    run(async {
        let (_dir, key) = document();
        let uri = key_to_uri(&key).unwrap();
        let (conn, mut peer) = connection(Encoding::Utf16, 1);
        let mut docs = Documents::new(ServerId(9));
        docs.ready(conn).await.unwrap();
        let version = docs
            .open(key.clone(), "typescriptreact", Buffer::new("<div/>\n"))
            .await
            .unwrap();
        assert_eq!(
            receive(&mut peer, "textDocument/didOpen").await,
            json!({"textDocument":{"uri":uri,"languageId":"typescriptreact","version":version,"text":"<div/>\n"}})
        );
        docs.save(&key).await.unwrap();
        assert_eq!(
            receive(&mut peer, "textDocument/didSave").await,
            json!({"textDocument":{"uri":uri}})
        );
        docs.close(&key).await.unwrap();
        assert_eq!(
            receive(&mut peer, "textDocument/didClose").await,
            json!({"textDocument":{"uri":uri}})
        );
        assert!(docs.version(&key).is_none());
        assert!(docs.buffer(&key).is_none());
    });
}
#[test]
fn edits_before_ready_flush_as_did_open_with_current_text() {
    run(async {
        let (_dir, key) = document();
        let mut docs = Documents::new(ServerId(9));
        let mut buffer = Buffer::new("old");
        docs.open(key.clone(), "typescript", buffer.clone())
            .await
            .unwrap();
        let record = apply(&mut buffer, vec![Change::new(0..3, "current😀")]);
        docs.change(&key, &record).await.unwrap();
        docs.save(&key).await.unwrap();
        let (conn, mut peer) = connection(Encoding::Utf8, 1);
        docs.ready(conn.clone()).await.unwrap();
        docs.ready(conn).await.unwrap();
        let params = receive(&mut peer, "textDocument/didOpen").await;
        assert_eq!(params["textDocument"]["text"], buffer.to_string());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), peer.receive())
                .await
                .is_err(),
            "pre-ready edits must not become didChange"
        );
    });
}
#[test]
fn restart_reopens_open_documents_with_fresh_versions() {
    run(async {
        let (_dir, key) = document();
        let mut docs = Documents::new(ServerId(9));
        let mut buffer = Buffer::new("old");
        let (conn, mut peer) = connection(Encoding::Utf16, 1);
        docs.ready(conn).await.unwrap();
        docs.open(key.clone(), "typescript", buffer.clone())
            .await
            .unwrap();
        let previous = receive(&mut peer, "textDocument/didOpen").await["textDocument"]["version"]
            .as_i64()
            .unwrap();
        docs.disconnected();
        let record = apply(&mut buffer, vec![Change::new(0..3, "latest😀")]);
        docs.change(&key, &record).await.unwrap();
        let (conn, mut peer2) = connection(Encoding::Utf8, 2);
        docs.ready(conn).await.unwrap();
        let params = receive(&mut peer2, "textDocument/didOpen").await;
        assert!(params["textDocument"]["version"].as_i64().unwrap() > previous);
        assert_eq!(params["textDocument"]["text"], "latest😀");
        assert_eq!(docs.server_id(), ServerId(9));
    });
}
#[test]
fn undo_and_reload_emit_did_change_that_resyncs() {
    run(async {
        let (_dir, key) = document();
        let mut docs = Documents::new(ServerId(1));
        let mut buffer = Buffer::new("a😀\n");
        let mut selections = SelectionSet::caret(0);
        let mut history = UndoHistory::new(Duration::from_millis(500));
        let (conn, mut peer) = connection(Encoding::Utf16, 1);
        docs.ready(conn).await.unwrap();
        docs.open(key.clone(), "typescript", buffer.clone())
            .await
            .unwrap();
        let mut text = receive(&mut peer, "textDocument/didOpen").await["textDocument"]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let tx = Transaction::new(
            vec![Change::new(1..5, "tiếng")],
            selections.clone(),
            selections.clone(),
        );
        let record = history
            .apply(
                &tx,
                &mut buffer,
                &mut selections,
                EditKind::Isolated,
                Duration::ZERO,
            )
            .unwrap();
        docs.change(&key, &record).await.unwrap();
        replay(
            &mut text,
            &receive(&mut peer, "textDocument/didChange").await,
            Encoding::Utf16,
        );
        assert_eq!(text, buffer.to_string());
        for record in history.undo(&mut buffer, &mut selections).unwrap() {
            docs.change(&key, &record).await.unwrap();
            replay(
                &mut text,
                &receive(&mut peer, "textDocument/didChange").await,
                Encoding::Utf16,
            );
        }
        assert_eq!(text, buffer.to_string());
        assert_eq!(text, "a😀\n");
        for record in history.redo(&mut buffer, &mut selections).unwrap() {
            docs.change(&key, &record).await.unwrap();
            replay(
                &mut text,
                &receive(&mut peer, "textDocument/didChange").await,
                Encoding::Utf16,
            );
        }
        assert_eq!(text, buffer.to_string());
        let len = buffer.len_bytes();
        let record = apply(
            &mut buffer,
            vec![Change::new(0..len, "reloaded\r\ntext😀\r\n")],
        );
        docs.change(&key, &record).await.unwrap();
        replay(
            &mut text,
            &receive(&mut peer, "textDocument/didChange").await,
            Encoding::Utf16,
        );
        assert_eq!(text, buffer.to_string());
    });
}
#[test]
fn applied_edit_replay_preserves_exact_bytes_without_renormalising() {
    let mut buffer = Buffer::new("a\rX\n");
    apply(&mut buffer, vec![Change::new(2..3, "")]);
    assert_eq!(buffer.to_string(), "a\r\n");
    let len = buffer.len_bytes();
    let record = apply(&mut buffer, vec![Change::new(0..len, "Q")]);
    let undo = record
        .invert()
        .apply(&mut buffer, &mut SelectionSet::caret(0))
        .unwrap();
    assert_eq!(buffer.to_string(), "a\r\n");
    assert_eq!(
        content_changes(&undo, Encoding::Utf16)
            .unwrap()
            .0
            .to_string(),
        buffer.to_string()
    );
}
#[test]
fn uri_with_query_or_fragment_is_rejected_even_for_an_existing_file() {
    let (_dir, key) = document();
    let uri = key_to_uri(&key).unwrap();
    assert_eq!(uri_to_key(&uri).unwrap(), key);
    for suffix in ["?q", "#a"] {
        let uri = format!("{uri}{suffix}");
        assert!(uri_to_key(&uri).is_err(), "{uri}");
    }
}
#[test]
fn opening_an_attached_document_again_keeps_its_version_and_sends_nothing() {
    run(async {
        let (_dir, key) = document();
        let (conn, mut peer) = connection(Encoding::Utf16, 1);
        let mut docs = Documents::new(ServerId(9));
        docs.ready(conn).await.unwrap();
        let version = docs
            .open(key.clone(), "typescript", Buffer::new("kept"))
            .await
            .unwrap();
        receive(&mut peer, "textDocument/didOpen").await;
        assert_eq!(
            docs.open(key.clone(), "typescript", Buffer::new("replacement"))
                .await
                .unwrap(),
            version
        );
        assert_eq!(docs.buffer(&key).unwrap().to_string(), "kept");
        assert!(
            tokio::time::timeout(Duration::from_millis(20), peer.receive())
                .await
                .is_err(),
            "a second open must not send another didOpen"
        );
    });
}
