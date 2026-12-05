use crate::{
    refactor_test_support::Workbench,
    state::{rust_scenes::RustScene, theme::Appearance},
    theme_adapter::ThemeAdapter,
};
use futures::FutureExt;
use gpui::TestAppContext;
use std::path::Path;
use tempest_syntax::Token;

#[gpui::test]
fn rust_scenes_highlight_settles_in_both_squall_themes(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rust-sample");
    let temporary = tempfile::tempdir().unwrap();
    let linked_root = temporary.path().join("Rust sample");
    std::os::unix::fs::symlink(fixture.canonicalize().unwrap(), &linked_root).unwrap();
    let tools = temporary.path().join("bin");
    std::fs::create_dir(&tools).unwrap();
    let path =
        std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();

    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&linked_root, cx);
        let scene = RustScene::Highlight;
        assert!(!work.read(|view, _| view.rust_scene_ready(scene)));
        work.update(|view, window, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            view.prepare_rust_scene_driver(path.clone());
            let mut probe = None;
            let resolution =
                crate::run_environment::path(view.run_environment.as_ref(), &mut probe, cx)
                    .now_or_never()
                    .expect("scene PATH should bypass the login shell");
            assert_eq!(resolution.path, path);
            assert!(!resolution.used_fallback);
            assert!(probe.is_none());
            view.arrange_rust_scene(scene, window, cx);
        });
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        work.until("Rust highlighting did not settle", |work| {
            work.read(|view, _| view.rust_scene_ready(scene))
        });
        work.read(|view, cx| {
            assert_eq!(cx.global::<ThemeAdapter>().theme.appearance, appearance);
            let doc = view.documents.active().unwrap();
            assert!(doc.matches_file_path(&work.root.join("src/lib.rs")));
            for token in [
                Token::Comment,
                Token::Keyword,
                Token::String,
                Token::Attribute,
            ] {
                assert!(doc.syntax.spans.iter().any(|span| span.token == token));
            }
            assert!(view.scene_caret_held());
            assert!(view.lsp_shutdown_started);
            assert!(view.language_server_process_id().is_none());
        });
        assert!(linked_root.join("Cargo.toml").is_file());
        assert!(linked_root.join("src/lib.rs").is_file());
    }
}
