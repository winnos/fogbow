//! Real capability contract of the pinned project-local TypeScript server.
use std::{path::Path, time::Duration};
use tempest_ui::state::lsp::{Environment, Event, Session};

#[test]
fn the_pinned_server_advertises_every_capability_the_features_need() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/ts-sample")
        .canonicalize()
        .unwrap();
    assert!(
        root.join("node_modules/.bin/typescript-language-server")
            .is_file(),
        "Run fixtures/ts-sample/prepare.sh first"
    );
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (session, mut events) = Session::start(root, true, Environment::default());
            let capabilities = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    match events.recv().await.unwrap() {
                        Event::State {
                            connection: Some(connection),
                            ..
                        } => break connection.capabilities,
                        Event::Error(error) => panic!("{error}"),
                        _ => (),
                    }
                }
            })
            .await
            .unwrap();
            session.shutdown().await;
            assert!(capabilities.hover);
            assert!(capabilities.type_definition);
            assert!(capabilities.implementation);
            assert!(capabilities.document_highlight);
            assert!(capabilities.document_symbol);
            assert!(capabilities.workspace_symbol);
            let signature = capabilities.signature_help.as_ref().unwrap();
            assert!(signature.trigger.contains(&'('));
            assert!(signature.trigger.contains(&','));
            let completion = capabilities.completion.as_ref().unwrap();
            assert!(completion.trigger.contains(&'.'));
            assert!(completion.resolve);
            assert!(capabilities.code_action.as_ref().unwrap().resolve);
            assert!(capabilities.rename.as_ref().unwrap().prepare);
            assert!(
                capabilities
                    .execute_commands
                    .iter()
                    .any(|command| command == "_typescript.applyRefactoring")
            );
            assert!(
                capabilities
                    .execute_commands
                    .iter()
                    .any(|command| command == "typescript.tsserverRequest")
            );
            let filters = &capabilities.will_rename;
            assert_eq!(filters.len(), 2);
            assert!(
                filters
                    .iter()
                    .all(|filter| filter.scheme.as_deref() == Some("file"))
            );
            assert_eq!(
                filters[0].pattern.matches,
                Some(tempest_lsp::capabilities::FileOperationKind::File)
            );
            assert_eq!(
                filters[0].pattern.glob,
                "**/*.{ts,js,jsx,tsx,mjs,mts,cjs,cts}"
            );
            assert_eq!(
                filters[1].pattern.matches,
                Some(tempest_lsp::capabilities::FileOperationKind::Folder)
            );
            assert_eq!(filters[1].pattern.glob, "**");
            assert!(capabilities.call_hierarchy);
            assert!(capabilities.inlay_hint);
        });
}
