use std::{path::Path, time::Duration};

use gpui::TestAppContext;
use tempest_lsp::lifecycle::State;
use tempest_scopes::BuiltIn;

use crate::{
    npm_hints_tests::copy_tree,
    refactor_test_support::Workbench,
    state::{scenes::ScopesScene, scopes::Field},
    theme_adapter::capture_size,
    tree::TreeScene,
};

fn fixture(cx: &mut TestAppContext) -> (Workbench, tempfile::TempDir) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("scopes-sample");
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/scopes-sample");
    copy_tree(&sample, &root);
    let mut work = Workbench::new(&root, cx);
    work.visual.simulate_resize(capture_size());
    work.update(|view, _, cx| {
        view.prepare_scopes_scene_driver();
        view.begin_folder_trust(temp.path().join("trust"), cx);
        view.arrange_tree(TreeScene::Main, cx);
    });
    work.until(
        "the main tree, scopes and trust prompt did not load",
        |work| {
            work.read(|view, cx| {
                view.tree_scene_ready(cx)
                    && view.scope_host.file.is_some()
                    && view.trust_dialog_visible()
            })
        },
    );
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    (work, temp)
}

fn advance(work: &mut Workbench, kind: ScopesScene) {
    work.update(|view, window, cx| {
        if !view.scopes_scene_ready(kind) {
            view.arrange_scopes_scene(kind, window, cx);
        }
    });
    work.settle();
}

fn ready(work: &Workbench, kind: ScopesScene) -> bool {
    work.read(|view, _| view.scopes_scene_ready(kind))
}

fn finish(work: &mut Workbench, kind: ScopesScene) {
    for _ in 0..8 {
        if ready(work, kind) {
            return;
        }
        advance(work, kind);
        work.visual
            .executor()
            .advance_clock(Duration::from_millis(200));
        work.settle();
    }
    assert!(ready(work, kind), "{kind:?} did not settle");
}

#[gpui::test]
fn the_settings_scene_is_ready_only_after_the_count_settles(cx: &mut TestAppContext) {
    let kind = ScopesScene::Settings;
    let (mut work, _temp) = fixture(cx);
    advance(&mut work, kind);
    assert!(!ready(&work, kind));
    assert!(work.read(|view, _| view.scope_host.preview.state.is_counting()));
    finish(&mut work, kind);
    work.read(|view, _| {
        assert_eq!(
            view.scope_settings()
                .unwrap()
                .selected_user()
                .unwrap()
                .name(),
            "src không test"
        );
        assert!(
            view.scope_host
                .preview
                .state
                .message()
                .unwrap()
                .starts_with("Matches 3 of ")
        );
        assert!(!view.scope_host.preview.task_pending());
    });
    assert!(work.bounds("scope-preview").is_some());
}

#[gpui::test]
fn the_invalid_scene_shows_the_parsers_own_column(cx: &mut TestAppContext) {
    let kind = ScopesScene::SettingsInvalid;
    let (mut work, _temp) = fixture(cx);
    finish(&mut work, kind);
    work.read(|view, _| {
        let row = view
            .scopes
            .users
            .iter()
            .position(|entry| entry.scope.name == "Broken")
            .unwrap();
        let error = view.scopes.users[row]
            .matcher
            .as_ref()
            .unwrap_err()
            .to_string();
        let settings = view.scope_settings().unwrap();
        assert_eq!(settings.selected, Some(BuiltIn::ALL.len() + row));
        assert!(error.starts_with("Column "));
        assert_eq!(
            settings.selected_error(Field::Pattern).as_deref(),
            Some(error.as_str())
        );
    });
    assert!(work.bounds("scope-pattern-error").is_some());
    assert!(work.bounds("scope-row-pattern-error-7").is_some());
    assert!(work.bounds("scope-preview").is_none());
}

#[gpui::test]
fn the_find_picker_scene_shows_the_checked_and_disabled_rows(cx: &mut TestAppContext) {
    let kind = ScopesScene::FindPicker;
    let (mut work, _temp) = fixture(cx);
    advance(&mut work, kind);
    assert!(!ready(&work, kind));
    finish(&mut work, kind);
    work.read(|view, _| {
        let picker = view.scope_picker().unwrap();
        let row = |label| picker.rows.iter().find(|row| row.label == label).unwrap();
        assert!(row("src không test").checked);
        assert!(!row("Changed Files").enabled);
        assert!(!row("Broken").enabled);
    });
    for selector in [
        "scope-picker-check-6",
        "scope-picker-reason-4",
        "scope-picker-reason-8",
    ] {
        assert!(work.bounds(selector).is_some(), "{selector} is missing");
    }
}

#[gpui::test]
fn each_scopes_scene_reaches_idle(cx: &mut TestAppContext) {
    for kind in [
        ScopesScene::Settings,
        ScopesScene::SettingsInvalid,
        ScopesScene::FindPicker,
    ] {
        let (mut work, _temp) = fixture(cx);
        finish(&mut work, kind);
        work.update(|view, _, cx| {
            assert_eq!(view.server_trust(), Some(false));
            assert!(view.lsp_environment.path.is_empty());
            view.lsp_status.state = Some(State::Starting);
            assert!(!view.scopes_scene_ready(kind));
            view.lsp_status.state = None;
            view.reset_caret(cx);
            assert!(!view.scopes_scene_ready(kind));
        });
        advance(&mut work, kind);
        work.visual.executor().advance_clock(Duration::from_secs(2));
        work.settle();
        assert!(ready(&work, kind), "{kind:?} did not remain idle");
    }
}
