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
