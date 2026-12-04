use crate::{
    actions,
    refactor_test_support::Workbench,
    state::{
        scenes::{self, Step},
        settings_dialog::Page,
    },
};
use gpui::TestAppContext;

#[gpui::test]
fn the_scaffold_sets_the_seeded_flag(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.update(|view, _, _| {
        assert!(!view.web_lsp.seeded_features);
        view.prepare_frameworks_scene_driver();
        assert!(view.web_lsp.seeded_features);
        assert!(view.lsp_shutdown_started);
    });
}

#[test]
fn every_fw_scene_uses_the_project_tree_and_the_driver_hook() {
    for name in scenes::names()
        .into_iter()
        .filter(|name| name.starts_with("fw-"))
    {
        let scene = scenes::find(name).unwrap();
        assert!(scene.tree_required, "{name}");
        assert!(
            matches!(
                scene.steps,
                [Step::ShowShell, Step::MainTree, Step::Frameworks(_)]
            ),
            "{name}"
        );
    }
}

#[gpui::test]
fn frameworks_settings_opens_after_the_existing_completion_group(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual.dispatch_action(actions::FrameworksSettings);
    work.settle();
    assert!(work.bounds("settings-frameworks-page").is_some());
    work.read(|view, _| {
        assert_eq!(
            view.settings_dialog.as_ref().unwrap().page,
            Page::Frameworks
        );
    });
    let postfix = work.bounds("settings-postfix-templates").unwrap();
    let code_vision = work.bounds("settings-code-vision").unwrap();
    let scopes = work.bounds("settings-scopes").unwrap();
    let page = work.bounds("settings-frameworks").unwrap();
    assert!(work.bounds("settings-frameworks-group").is_none());
    assert!(postfix.bottom() <= code_vision.top());
    assert_eq!(code_vision.bottom(), scopes.top());
    assert_eq!(scopes.bottom(), page.top());
    let tools = work.bounds("settings-tools-group").unwrap();
    assert_eq!(page.bottom(), tools.top());
}

#[gpui::test]
fn spans_shift_while_composing_in_a_script_block(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    use tempest_syntax::Token;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let source = "<script setup lang='ts'>\n// comment\nconst count: number = 1;\n</script>";
    let path = work.write("Comp.vue", source);
    work.open(&path);
    work.until("Vue syntax did not settle", |work| {
        work.read(|view, _| {
            view.active_syntax_ready()
                && view
                    .documents
                    .active()
                    .unwrap()
                    .syntax
                    .spans
                    .iter()
                    .any(|span| {
                        span.token == Token::Keyword
                            && span.range.start == source.find("const").unwrap()
                    })
        })
    });
    let original = source.find("const").unwrap();
    let marked = "tiếng ";
    work.update(|view, window, cx| {
        view.select_at(source.find("comment").unwrap(), false, false, cx);
        view.replace_and_mark_text_in_range(None, marked, None, window, cx);
        let (buffer, _) = view.visible_snapshot().unwrap();
        assert_eq!(
            buffer.to_string().find("const"),
            Some(original + marked.len())
        );
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            source
        );
        let (_, _, preview) = view.editor_snapshot().unwrap();
        let mut spans = view
            .documents
            .active()
            .unwrap()
            .syntax
            .spans
            .as_ref()
            .clone();
        tempest_syntax::shift_spans(&mut spans, &preview.unwrap());
        assert!(spans.iter().any(
            |span| span.token == Token::Keyword && span.range.start == original + marked.len()
        ));
        view.commit_composition();
        assert!(
            view.documents
                .active()
                .unwrap()
                .syntax
                .spans
                .iter()
                .any(|span| span.token == Token::Keyword
                    && span.range.start == original + marked.len())
        );
    });
}

#[cfg(target_os = "macos")]
#[test]
fn the_install_command_is_a_chip_with_a_copy_action() {
    use crate::{
        state::{frameworks_scenes::FrameworksScene, trust::FolderTrust},
        test_support::native_text_context,
        theme_adapter::{ThemeAdapter, capture_size, color, length},
    };
    use gpui::{Corners, EntityInputHandler, TextRun};

    let mut cx = native_text_context();
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), &mut cx);
    work.visual.simulate_resize(capture_size());
    work.update(|view, window, _| {
        window.activate_window();
        view.prepare_frameworks_scene_driver();
        let (trust, result) = FolderTrust::load(
            view.project_root.clone().unwrap(),
            root.path().join("trust"),
        )
        .persist();
        result.unwrap();
        view.folder_trust = Some(trust);
    });
    let scene = FrameworksScene::SettingsFrameworks;
    std::fs::create_dir(root.path().join("src")).unwrap();
    let path = work.write(scene.file(), "export const value = 1;\n");
    work.open(&path);
    work.until("Frameworks file did not load", |work| {
        work.read(|view, _| view.web_document_ready(scene.file()))
    });
    work.update(|view, window, cx| view.arrange_frameworks_scene(scene, window, cx));
    work.settle();
    assert!(work.read(|view, _| view.frameworks_scene_ready(scene)));

    let commands = [
        (
            "framework-install-command-vue",
            "framework-install-copy-vue",
            "npm i -D @vue/language-server @vue/typescript-plugin",
        ),
        (
            "framework-install-command-angular",
            "framework-install-copy-angular",
            "npm i -D @angular/language-server",
        ),
        (
            "framework-install-command-svelte",
            "framework-install-copy-svelte",
            "npm i -D svelte-language-server",
        ),
    ];
    let assert_clipboard = |work: &mut Workbench, command| {
        let text = work
            .visual
            .update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(text.as_deref(), Some(command));
    };
    for (chip, copy, command) in commands {
        let bounds = work
            .bounds(chip)
            .unwrap_or_else(|| panic!("missing {chip}"));
        work.visual.update(|window, cx| {
            let a = cx.global::<ThemeAdapter>();
            let scale = window.scale_factor();
            let corners = Corners::all(length(a.scales.radius.sm)).scale(scale);
            assert!(
                window.painted_quads().iter().any(|quad| {
                    quad.bounds == bounds.scale(scale)
                        && quad.background == color(a.theme.color.surface_chrome).into()
                        && quad.corner_radii == corners
                }),
                "{chip} must paint the chrome fill and small corners"
            );
            let style = &a.scales.typography.code_sm;
            let width = window
                .text_system()
                .shape_line(
                    command.into(),
                    length(style.size),
                    &[TextRun {
                        len: command.len(),
                        font: a.font(true, style, false),
                        color: color(a.theme.color.text_primary),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                )
                .width;
            assert_eq!(
                bounds.size.width - length(2. * a.scales.space.step_1),
                width.ceil()
            );
        });
        work.click(copy);
        assert_clipboard(&mut work, command);
    }

    work.click("alias-manual");
    work.click("alias-path");
    work.mark("đ");
    work.update(|view, window, cx| {
        assert!(view.marked_text_range(window, cx).is_some());
        view.alias_settings_scroll
            .set_offset(gpui::Point::default());
        cx.notify();
    });
    work.settle();
    let (_, copy, command) = commands[0];
    work.click(copy);
    work.update(|view, window, cx| {
        assert_eq!(view.text_target().unwrap().buffer.serialize(), "đ");
        assert!(view.marked_text_range(window, cx).is_none());
        assert!(view.focus_handle.is_focused(window));
    });
    assert_clipboard(&mut work, command);
    assert!(!root.path().join(".tempest/resolve.json").exists());
}

#[gpui::test]
fn the_install_command_chip_uses_the_chrome_fill_in_both_themes(cx: &mut TestAppContext) {
    use crate::{
        state::{frameworks_scenes::FrameworksScene, theme::Appearance, trust::FolderTrust},
        theme_adapter::{ThemeAdapter, capture_size, color, length},
    };
    use gpui::Corners;

    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    work.visual.simulate_resize(capture_size());
    work.update(|view, window, _| {
        window.activate_window();
        view.prepare_frameworks_scene_driver();
        let (trust, result) = FolderTrust::load(
            view.project_root.clone().unwrap(),
            root.path().join("trust"),
        )
        .persist();
        result.unwrap();
        view.folder_trust = Some(trust);
    });
    let scene = FrameworksScene::SettingsFrameworks;
    std::fs::create_dir(root.path().join("src")).unwrap();
    let path = work.write(scene.file(), "export const value = 1;\n");
    work.open(&path);
    work.until("Frameworks file did not load", |work| {
        work.read(|view, _| view.web_document_ready(scene.file()))
    });
    work.update(|view, window, cx| view.arrange_frameworks_scene(scene, window, cx));
    work.settle();

    for appearance in [Appearance::Dark, Appearance::Light] {
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        work.settle();
        for (chip, copy) in [
            (
                "framework-install-command-vue",
                "framework-install-copy-vue",
            ),
            (
                "framework-install-command-angular",
                "framework-install-copy-angular",
            ),
            (
                "framework-install-command-svelte",
                "framework-install-copy-svelte",
            ),
        ] {
            let bounds = work
                .bounds(chip)
                .unwrap_or_else(|| panic!("missing {chip} in {appearance:?}"));
            assert!(
                work.bounds(copy).is_some(),
                "{chip} has no Copy action in {appearance:?}"
            );
            work.visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                let a = cx.global::<ThemeAdapter>();
                let scale = window.scale_factor();
                let corners = Corners::all(length(a.scales.radius.sm)).scale(scale);
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        quad.bounds == bounds.scale(scale)
                            && quad.background == color(a.theme.color.surface_chrome).into()
                            && quad.corner_radii == corners
                    }),
                    "{chip} must paint the chrome fill and small corners in {appearance:?}"
                );
            });
        }
    }
}
