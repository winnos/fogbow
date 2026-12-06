use super::{INSTALL_HINT, segment_label, server_detail};
use crate::{
    refactor_test_support::Workbench,
    state::{actions::ActionId, menu::Row},
};
use gpui::TestAppContext;
use tempest_lsp::{
    lifecycle::State,
    web::{ServerKind, install_hint},
};

#[test]
fn install_command_splits_the_reason_from_the_command() {
    use super::install_command;

    for (kind, reason, command) in [
        (
            ServerKind::Vue,
            "Vue language server is not installed",
            "npm i -D @vue/language-server @vue/typescript-plugin",
        ),
        (
            ServerKind::Angular,
            "Angular language server is not installed",
            "npm i -D @angular/language-server",
        ),
        (
            ServerKind::Svelte,
            "Svelte language server is not installed",
            "npm i -D svelte-language-server",
        ),
    ] {
        assert_eq!(
            install_command(install_hint(kind).unwrap()),
            Some((reason, command))
        );
    }
    let reason = "Vue language server needs TypeScript in the project";
    assert_eq!(
        install_command(&format!("{reason}. Run `npm i -D typescript`")),
        Some((reason, "npm i -D typescript"))
    );
    assert_eq!(install_command("Waiting for folder trust"), None);
}

#[test]
fn web_status_describes_each_lifecycle_state() {
    use tempest_lsp::lifecycle::Encoding;

    let ready = State::Ready {
        encoding: Encoding::Utf8,
        generation: 1,
    };
    let missing = State::NotFound("Node.js is not on PATH".into());
    let failed = State::Stopped("Language server exited".into());
    for (state, waiting, expected) in [
        (None, false, "CSS · not started"),
        (None, true, "CSS · waiting for trust"),
        (Some(&State::Starting), false, "CSS · starting"),
        (Some(&ready), false, "CSS"),
        (Some(&missing), false, "CSS · not installed"),
        (Some(&failed), false, "CSS · failed"),
    ] {
        assert_eq!(segment_label(ServerKind::Css, state, waiting), expected);
    }
    assert_eq!(server_detail(Some(&missing)), "Node.js is not on PATH");
    assert_eq!(server_detail(Some(&failed)), "Language server exited");
}

#[gpui::test]
fn the_web_menu_displays_discovery_reasons_and_the_install_hint(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    let path = work.write("index.html", "<p>hello</p>\n");
    work.open(&path);
    for (reason, expected) in [
        (
            format!("HTML language server is not installed. Run `{INSTALL_HINT}`"),
            vec![
                "HTML language server is not installed",
                "npm i -g vscode-langservers-extracted",
            ],
        ),
        (
            "The PATH language server is inside the untrusted folder".into(),
            vec!["The PATH language server is inside the untrusted folder"],
        ),
        (
            "Node.js is not on PATH".into(),
            vec!["Node.js is not on PATH"],
        ),
    ] {
        work.update(|view, _, cx| {
            view.clear_menu(cx);
            view.web_lsp.scene_status = Some((ServerKind::Html, State::NotFound(reason)));
        });
        work.settle();
        work.click("web-server-status");
        work.read(|view, _| {
            assert_eq!(
                view.web_server_status_label().as_deref(),
                Some("HTML · not installed")
            );
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert_eq!(
                rows[..expected.len()]
                    .iter()
                    .map(Row::title)
                    .collect::<Vec<_>>(),
                expected
            );
            assert!(
                rows[..expected.len()]
                    .iter()
                    .all(|row| !row.enabled && !row.is_separator())
            );
            assert_eq!(
                rows[expected.len() + 1].action,
                Some(ActionId::RestartWebLanguageServers)
            );
            assert_eq!(
                rows[expected.len() + 2].action,
                Some(ActionId::WebLanguageSettings)
            );
        });
        assert!(work.bounds("menu-row-title-0-0").is_some());
    }
    work.click("menu-row-0-3");
    assert!(work.bounds("settings-web-languages-page").is_some());
}

#[gpui::test]
fn a_framework_install_hint_becomes_a_reason_row_and_a_command_row(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_frameworks_scene_driver());
    let path = work.write("App.vue", "<template><p>hello</p></template>\n");
    work.open(&path);
    work.update(|view, _, cx| {
        let kind = ServerKind::Vue;
        view.web_lsp.scene_status =
            Some((kind, State::NotFound(install_hint(kind).unwrap().into())));
        cx.notify();
    });
    work.settle();
    work.click("web-server-status");
    work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        let details = rows
            .iter()
            .take_while(|row| !row.is_separator())
            .collect::<Vec<_>>();
        assert_eq!(
            details.iter().map(|row| row.title()).collect::<Vec<_>>(),
            [
                "Vue language server is not installed",
                "npm i -D @vue/language-server @vue/typescript-plugin",
            ]
        );
        assert!(details.iter().all(|row| !row.enabled));
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[3].action, Some(ActionId::RestartWebLanguageServers));
        assert_eq!(rows[4].action, Some(ActionId::FrameworksSettings));
    });
}

#[test]
fn web_status_describes_the_rust_lifecycle() {
    use tempest_lsp::lifecycle::Encoding;

    let ready = State::Ready {
        encoding: Encoding::Utf8,
        generation: 1,
    };
    let missing = State::NotFound(install_hint(ServerKind::Rust).unwrap().into());
    let untrusted = State::NotFound("rust-analyzer requires a trusted folder".into());
    let failed = State::Stopped("Language server exited".into());
    for (state, waiting, expected) in [
        (None, true, "Rust · needs trust"),
        (Some(&State::Starting), false, "Rust · starting"),
        (Some(&ready), false, "Rust"),
        (Some(&missing), false, "Rust · not installed"),
        (Some(&untrusted), false, "Rust · needs trust"),
        (Some(&failed), false, "Rust · failed"),
    ] {
        assert_eq!(segment_label(ServerKind::Rust, state, waiting), expected);
    }
}

#[gpui::test]
fn web_status_rust_copy_uses_the_displayed_command(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    let rust = work.write("lib.rs", "pub struct Greeting;\n");
    work.open(&rust);

    let copy = ActionId::CopyRustAnalyzerInstallCommand;
    assert!(!copy.spec().palette_listable);
    for (reason, command) in [
        (
            "rust-analyzer is not installed",
            "rustup component add rust-analyzer",
        ),
        (
            "rust-analyzer is not installed for nightly",
            "rustup component add rust-analyzer --toolchain nightly",
        ),
    ] {
        work.update(|view, _, cx| {
            view.web_lsp.scene_status = Some((
                ServerKind::Rust,
                State::NotFound(format!("{reason}. Run `{command}`")),
            ));
            cx.notify();
        });
        work.settle();
        work.click("web-server-status");
        work.read(|view, _| {
            assert_eq!(
                view.web_server_status_label().as_deref(),
                Some("Rust · not installed")
            );
            let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
            assert_eq!(rows.len(), 6);
            assert_eq!(rows[0].title(), reason);
            assert_eq!(rows[1].title(), command);
            assert!(!rows[0].enabled && !rows[1].enabled);
            assert_eq!(rows[2].title(), "Copy");
            assert_eq!(rows[2].action, Some(copy));
            assert!(rows[2].enabled);
            assert!(rows[3].is_separator());
            assert_eq!(rows[4].title(), "Restart Rust Language Server");
            assert!(!rows[4].enabled);
            assert_eq!(rows[5].action, Some(ActionId::RustSettings));
        });
        work.click("menu-row-0-2");
        work.visual.update(|_, cx| {
            assert_eq!(
                cx.read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(command)
            );
        });
    }

    work.update(|view, _, cx| {
        view.web_lsp.scene_status = Some((
            ServerKind::Rust,
            State::NotFound("rust-analyzer requires a trusted folder".into()),
        ));
        cx.notify();
    });
    work.settle();
    work.click("web-server-status");
    work.read(|view, _| {
        assert_eq!(
            view.web_server_status_label().as_deref(),
            Some("Rust · needs trust")
        );
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].title(), "rust-analyzer requires a trusted folder");
        assert!(rows.iter().all(|row| row.action != Some(copy)));
        assert_eq!(rows[3].action, Some(ActionId::RustSettings));
    });
}

#[gpui::test]
fn web_status_css_install_menu_has_no_copy_row(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    let css = work.write("app.css", "body { display: grid; }\n");
    work.open(&css);
    work.update(|view, _, cx| {
        view.web_lsp.scene_status = Some((
            ServerKind::Css,
            State::NotFound(format!(
                "CSS language server is not installed. Run `{INSTALL_HINT}`"
            )),
        ));
        cx.notify();
    });
    work.settle();
    work.click("web-server-status");
    work.read(|view, _| {
        let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].title(), "CSS language server is not installed");
        assert_eq!(rows[1].title(), INSTALL_HINT);
        assert!(rows[2].is_separator());
        assert_eq!(rows[3].action, Some(ActionId::RestartWebLanguageServers));
        assert_eq!(rows[4].action, Some(ActionId::WebLanguageSettings));
    });
}
