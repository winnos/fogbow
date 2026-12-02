//! Exercise the production launcher and protocol against the offline W1a pins.
use std::{fs, path::Path, time::Duration};
use tempest_lsp::{
    completion::{self, Trigger},
    hover::{self, MarkupKind},
    lifecycle::{Event, Server, State},
    sync::{Documents, key_to_uri, path_to_uri},
    web::{self, ServerKind::Tailwind},
};
use tempest_project::DocumentKey;
use tempest_text::Buffer;

#[test]
fn pinned_v3_and_v4_complete_hover_and_lint() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for (major, color, css) in [
            (3, "#ef4444", "src/input.css"),
            (4, "#fb2c36", "src/app.css"),
        ] {
            check(major, color, css).await;
        }
    });
}

async fn check(major: u32, color: &str, css: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../fixtures/tailwind-v{major}"))
        .canonicalize()
        .unwrap();
    assert!(
        web::local_tailwind_server(&root).is_some(),
        "Run fixtures/web-sample/prepare.sh first"
    );
    let path = std::env::var_os("PATH").unwrap_or_default();
    let discovery = web::discover(Tailwind, &root, true, &path);
    let mut options = web::options(Tailwind, root.clone(), path_to_uri(&root).unwrap(), true);
    options.path = path;
    let (mut server, mut events) = Server::start(discovery, options);
    let result = tokio::time::timeout(Duration::from_secs(20), async {
        let connection = loop {
            if let Some(Event::State { state, .. }) = events.recv().await {
                match state {
                    State::Ready { .. } => break server.connection().unwrap(),
                    State::NotFound(reason) | State::Stopped(reason) => {
                        panic!("Tailwind v{major}: {reason}")
                    }
                    _ => {}
                }
            }
        };
        let mut documents = Documents::new(server.id());
        documents.ready(connection.clone()).await.unwrap();
        for (name, language, attr) in [
            ("src/index.html", "html", "class"),
            ("src/card.tsx", "typescriptreact", "className"),
        ] {
            let key = DocumentKey::new(root.join(name)).unwrap();
            let source = format!("<main {attr}=\"bg- bg-red-500\">Tailwind</main>");
            let buffer = Buffer::new(&source);
            let byte = source.find("bg-").unwrap() + "bg-".len();
            let uri = key_to_uri(&key).unwrap();
            documents
                .open(key, language, buffer.snapshot())
                .await
                .unwrap();
            let item = loop {
                let completions = completion::request(
                    connection.clone(),
                    uri.clone(),
                    connection.encoding.position(&buffer, byte),
                    Trigger::Character('-'),
                )
                .await
                .unwrap();
                if let Some(item) = completions
                    .items
                    .into_iter()
                    .find(|item| item.label == "bg-red-500")
                {
                    break item;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            };
            assert_eq!(item.kind, 16);
            let documentation = item.documentation.unwrap();
            assert_eq!(documentation.kind, MarkupKind::PlainText);
            assert_eq!(documentation.text, color);
            assert!(tempest_syntax::color::parse(&documentation.text).is_some());
            let hovered = hover::request(
                connection.clone(),
                uri,
                connection.encoding.position(&buffer, byte + 2),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(hovered.contents.iter().any(|part| {
                part.text.contains(".bg-red-500") && part.text.contains("background-color")
            }));
        }
        let key = DocumentKey::new(root.join(css)).unwrap();
        let uri = key_to_uri(&key).unwrap();
        let source = fs::read_to_string(key.path()).unwrap() + "\n.card { @apply p-2 p-4; }\n";
        documents
            .open(key, "css", Buffer::new(&source))
            .await
            .unwrap();
        loop {
            if let Some(Event::Diagnostics(batch)) = events.recv().await
                && batch.uri == uri
                && batch.diagnostics.iter().any(|diagnostic| {
                    diagnostic.source.as_deref() == Some("tailwindcss")
                        && diagnostic.code.as_ref().and_then(serde_json::Value::as_str)
                            == Some("cssConflict")
                        && diagnostic.message == "'p-2' applies the same CSS properties as 'p-4'."
                })
            {
                break;
            }
        }
    })
    .await;
    server.shutdown().await;
    result.unwrap_or_else(|_| {
        panic!("Tailwind v{major} did not complete, hover and lint both fixtures")
    });
}
