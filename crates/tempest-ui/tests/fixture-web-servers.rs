//! Offline completion, hover and formatting contracts against the pinned web servers.
use serde_json::json;
use std::{path::Path, time::Duration};
use tempest_lsp::{
    completion::{self, Trigger},
    discovery::Discovery,
    formatting::{self, FormattingOptions},
    hover,
    lifecycle::{Event, Server, State},
    sync::path_to_uri,
    web::{self, ServerKind},
};
use tempest_text::Buffer;

#[test]
fn pinned_web_servers_complete_hover_and_format() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/web-sample")
        .canonicalize()
        .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        for (kind, language, path, text, prefix, label, hover_word) in [
            (
                ServerKind::Css,
                "css",
                "styles/app.css",
                ".card{color:red;\n display:block;\n}\n",
                "dis",
                "display",
                "color",
            ),
            (
                ServerKind::Html,
                "html",
                "index.html",
                "<main cl>\n<p>hello</p>\n</main>\n",
                "<main cl",
                "class",
                "main",
            ),
        ] {
            tokio::time::timeout(Duration::from_secs(15), async {
                assert!(root.join(format!("node_modules/.bin/vscode-{language}-language-server")).is_file(),
                    "Run fixtures/web-sample/prepare.sh first");
                let options = web::options(kind, root.clone(), path_to_uri(&root).unwrap(), true);
                let discovery = web::discover(kind, &root, true, &options.path);
                assert!(matches!(discovery, Discovery::Found(_)), "{discovery:?}");
                let (mut server, mut events) = Server::start(discovery, options);
                loop {
                    match events.recv().await.expect("web server exited") {
                        Event::State { state: State::Ready { .. }, .. } => break,
                        Event::State { state: State::NotFound(reason) | State::Stopped(reason), .. } => {
                            panic!("{kind:?}: {reason}");
                        }
                        _ => (),
                    }
                }
                let connection = server.connection().unwrap();
                let uri = path_to_uri(root.join(path)).unwrap();
                let buffer = Buffer::new(text);
                connection.router.notify("textDocument/didOpen", json!({
                    "textDocument": {"uri": uri, "languageId": language, "version": 1, "text": text}
                })).await.unwrap();
                let position = |byte| connection.encoding.position(&buffer, byte);
                let completion = completion::request(
                    connection.clone(),
                    uri.clone(),
                    position(text.find(prefix).unwrap() + prefix.len()),
                    Trigger::Invoked,
                ).await.unwrap();
                let item = completion.items.iter().find(|item| item.label == label)
                    .unwrap_or_else(|| panic!("{kind:?} did not suggest {label}"));
                if kind == ServerKind::Html {
                    let resolved = completion::resolve(connection.clone(), &item.raw).await.unwrap();
                    assert_eq!(resolved.label, label);
                    assert!(resolved.documentation.is_some());
                }
                let hover = hover::request(
                    connection.clone(),
                    uri.clone(),
                    position(text.find(hover_word).unwrap() + 1),
                ).await.unwrap().expect("expected documentation");
                assert!(hover.contents.iter().any(|markup| !markup.text.is_empty()));

                let edits = formatting::request(connection, &uri, None, FormattingOptions {
                    tab_size: 2,
                    insert_spaces: true,
                    ..Default::default()
                }).await.unwrap();
                assert!(edits.iter().any(|edit| edit.new_text.contains("\n  ")), "{kind:?}: {edits:?}");
                println!("{kind:?} suggested {label}, returned documentation for {hover_word}, and formatted {path}.");
                server.shutdown().await;
            }).await.unwrap_or_else(|_| panic!("{kind:?} fixture timed out"));
        }
    });
}
