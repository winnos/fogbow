use crate::{lsp::server_language, refactor_test_support::Workbench, state::web_scenes::WebScene};
use gpui::TestAppContext;
use std::path::Path;
use tempest_syntax::Token;

#[gpui::test]
fn web_scenes_open_highlighted_fixtures_without_the_typescript_server(cx: &mut TestAppContext) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    for (kind, file, expected) in [
        (WebScene::CssHighlight, "styles/app.css", Token::Property),
        (
            WebScene::ScssHighlight,
            "styles/theme.scss",
            Token::Variable,
        ),
        (
            WebScene::LessHighlight,
            "styles/legacy.less",
            Token::Variable,
        ),
        (WebScene::HtmlHighlight, "index.html", Token::Tag),
    ] {
        assert!(!work.read(|view, _| view.web_scene_ready(kind)));
        work.update(|view, window, cx| view.arrange_web_scene(kind, window, cx));
        work.settle();
        work.visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        work.until(file, |work| work.read(|view, _| view.web_scene_ready(kind)));
        work.read(|view, _| {
            let doc = view.documents.active().unwrap();
            assert!(doc.matches_file_path(&work.root.join(file)));
            assert!(doc.syntax.spans.iter().any(|span| span.token == expected));
            assert_eq!(server_language(doc), None);
        });
    }
}

#[gpui::test]
fn emmet_scenes_reach_readiness_in_both_squall_themes(cx: &mut TestAppContext) {
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use std::time::{Duration, Instant};

    cx.executor().allow_parking();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    for appearance in [Appearance::Dark, Appearance::Light] {
        for scene in [
            WebScene::EmmetHtmlBefore,
            WebScene::EmmetHtml,
            WebScene::EmmetJsxBefore,
            WebScene::EmmetJsx,
            WebScene::EmmetCss,
            WebScene::EmmetError,
        ] {
            let mut work = Workbench::new(&root, cx);
            work.visual.update(|window, cx| {
                window.activate_window();
                cx.set_global(ThemeAdapter::new(appearance));
            });
            work.update(|view, _, _| view.prepare_web_scene_driver());
            assert!(!work.read(|view, _| view.web_scene_ready(scene)));
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
                work.settle();
                if work.read(|view, _| view.web_scene_ready(scene)) {
                    break;
                }
                assert!(Instant::now() < deadline, "{appearance:?} {scene:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

#[gpui::test]
fn web_language_server_scenes_paint_their_ready_surfaces_in_both_themes(cx: &mut TestAppContext) {
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use std::time::{Duration, Instant};

    cx.executor().allow_parking();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (scene, selectors) in [
            (
                WebScene::CssDiagnostics,
                &[
                    "web-server-status",
                    "problems-detail-css · unknownProperties",
                ][..],
            ),
            (
                WebScene::CssStatusReady,
                &["web-server-status", "menu-row-title-0-0", "menu-row-0-2"][..],
            ),
            (
                WebScene::StatusNotInstalled,
                &["web-server-status", "menu-row-title-0-1", "menu-row-0-3"][..],
            ),
            (
                WebScene::SettingsLanguages,
                &[
                    "settings-web-languages-page",
                    "settings-web-restart",
                    "settings-languages-group",
                    "settings-typescript-server",
                    "settings-web-languages",
                    "settings-web-server-CSS",
                    "settings-web-server-HTML",
                    "settings-web-server-Tailwind CSS",
                    "settings-web-server-Stylelint",
                    "settings-tailwind-unknown-class",
                    "settings-stylelint-enabled",
                    "settings-emmet-enabled",
                    "settings-emmet-jsx",
                ][..],
            ),
        ] {
            let mut work = Workbench::new(&root, cx);
            work.visual
                .update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
            work.update(|view, _, _| view.prepare_web_scene_driver());
            assert!(!work.read(|view, _| view.web_scene_ready(scene)));
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
                work.settle();
                if work.read(|view, _| view.web_scene_ready(scene)) {
                    break;
                }
                assert!(Instant::now() < deadline, "{appearance:?} {scene:?}");
                std::thread::sleep(Duration::from_millis(10));
            }
            for &selector in selectors {
                assert!(
                    work.bounds(selector).is_some(),
                    "{appearance:?} {scene:?}: missing {selector}"
                );
            }
            work.read(|view, _| {
                assert!(view.lsp_session.is_none());
                assert!(!view.web_lsp_settled());
                if let WebScene::StatusNotInstalled = scene {
                    let rows = &view.menu.as_ref().unwrap().state.levels[0].rows;
                    assert_eq!(rows[1].title(), "npm i -g vscode-langservers-extracted");
                }
            });
        }
    }
}

#[gpui::test]
fn web_completion_and_hover_scenes_paint_in_both_themes(cx: &mut TestAppContext) {
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};
    use std::time::{Duration, Instant};

    cx.executor().allow_parking();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/web-sample");
    for appearance in [Appearance::Dark, Appearance::Light] {
        for (scene, selector) in [
            (WebScene::CssCompletion, "completion-popup"),
            (WebScene::HtmlCompletion, "completion-popup"),
            (WebScene::CssHover, "hover-documentation"),
            (WebScene::TailwindCompletion, "completion-swatch-0"),
            (WebScene::TailwindHover, "hover-documentation"),
            (
                WebScene::TailwindApplyDiagnostic,
                "problems-detail-tailwindcss · cssConflict",
            ),
            (
                WebScene::TailwindUnknownClass,
                "diagnostic-text-unknownClass-0",
            ),
            (
                WebScene::StylelintProblems,
                "problems-detail-stylelint · color-hex-length",
            ),
            (WebScene::StylelintActions, "intentions-action-1"),
        ] {
            let fixture = if matches!(
                scene,
                WebScene::TailwindCompletion
                    | WebScene::TailwindHover
                    | WebScene::TailwindApplyDiagnostic
                    | WebScene::TailwindUnknownClass
            ) {
                root.with_file_name("tailwind-v4")
            } else {
                root.clone()
            };
            let mut work = Workbench::new(&fixture, cx);
            work.visual.update(|window, cx| {
                window.activate_window();
                cx.set_global(ThemeAdapter::new(appearance));
            });
            work.update(|view, _, _| view.prepare_web_scene_driver());
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                work.update(|view, window, cx| view.arrange_web_scene(scene, window, cx));
                crate::web_completion_tests::frame(&mut work);
                if work.read(|view, _| view.web_scene_ready(scene)) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "{appearance:?} {scene:?} was never ready"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(
                work.bounds(selector).is_some(),
                "{appearance:?} {scene:?} {selector}"
            );
            work.read(|view, _| {
                assert!(view.web_lsp.seeded_features);
                assert!(view.lsp_session.is_none());
                assert!(!view.web_lsp_settled());
            });
        }
    }
}
