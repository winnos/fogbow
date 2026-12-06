use crate::{
    foundation::Foundation,
    input::tests::state,
    state::{settings::Settings, theme::Appearance, trust::FolderTrust},
    theme_adapter::ThemeAdapter,
};
use gpui::{Entity, TestAppContext, VisualTestContext};

fn setup(
    cx: &mut TestAppContext,
    text: &str,
    config: Option<&str>,
    settings: Settings,
) -> (tempfile::TempDir, Entity<Foundation>, VisualTestContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    std::fs::write(root.join("a.txt"), text).unwrap();
    if let Some(config) = config {
        std::fs::write(root.join(".editorconfig"), config).unwrap();
    }
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
        crate::theme_adapter::register_fonts(app);
        app.bind_keys(crate::actions::key_bindings(app));
    });
    let window = cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.apply_settings(Ok(settings), cx);
        view.open_project(root.clone(), cx);
        view.open_document(root.join("a.txt"), cx);
        view.focus_editor(window, cx);
        view
    });
    let owner = window.root(cx).unwrap();
    let visual = VisualTestContext::from_window(window.into(), cx);
    visual.run_until_parked();
    (temp, owner, visual)
}

#[gpui::test]
fn tab_inserts_four_spaces_under_indent_size_4(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(
        cx,
        "",
        Some("[*]\nindent_style=space\nindent_size=4\n"),
        Settings {
            tab_size: 2,
            insert_spaces: false,
            ..Default::default()
        },
    );
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "    ");
}

#[gpui::test]
fn tab_inserts_a_tab_under_indent_style_tab(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(
        cx,
        "",
        Some("[*]\nindent_style=tab\nindent_size=8\n"),
        Settings::default(),
    );
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "\t");
}

#[gpui::test]
fn file_without_editorconfig_uses_the_setting(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(
        cx,
        "",
        None,
        Settings {
            tab_size: 3,
            ..Default::default()
        },
    );
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "   ");
    owner.update(&mut v, |view, cx| {
        view.apply_settings(
            Ok(Settings {
                tab_size: 6,
                insert_spaces: false,
                ..Default::default()
            }),
            cx,
        );
    });
    v.run_until_parked();
    v.simulate_keystrokes("tab");
    assert_eq!(
        state(&owner, &v).0,
        "   \t",
        "literal-tab insertion remains reachable through user settings"
    );
}

#[gpui::test]
fn tab_width_changes_the_displayed_tab_stop(cx: &mut TestAppContext) {
    let (_temp, owner, mut v) = setup(
        cx,
        "a\tb",
        Some("[*]\ntab_width=8\n"),
        Settings {
            tab_size: 2,
            ..Default::default()
        },
    );
    v.update(|window, cx| {
        let view = owner.read(cx);
        let bounds = view.input.bounds.unwrap().1;
        let start = view.input_range_bounds(0..0, bounds, window, cx).unwrap();
        let before = view.input_range_bounds(1..1, bounds, window, cx).unwrap();
        let after = view.input_range_bounds(2..2, bounds, window, cx).unwrap();
        let cell = f32::from(before.left() - start.left());
        assert!((f32::from(after.left() - start.left()) - 8. * cell).abs() < 0.01);
        assert_eq!(view.input_index_at(after.origin, window, cx), Some(2));
    });
}

#[gpui::test]
fn long_line_segments_are_rebuilt_after_a_tab_width_change(cx: &mut TestAppContext) {
    let text = "a\t".repeat(crate::state::editor::LONG_LINE_BYTES);
    let unwrapped = Settings {
        soft_wrap_files: String::new(),
        ..Default::default()
    };
    let (_temp, owner, mut v) = setup(cx, &text, None, unwrapped.clone());
    let (before, version) = owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let index = doc.viewport.borrow().segments[&0].clone();
        (index, doc.version)
    });
    owner.update(&mut v, |view, cx| {
        view.apply_settings(
            Ok(Settings {
                tab_size: 8,
                ..unwrapped
            }),
            cx,
        );
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let viewport = doc.viewport.borrow();
        let after = &viewport.segments[&0];
        assert_eq!(doc.version, version);
        assert!(!std::sync::Arc::ptr_eq(&before, after));
        assert!(
            (after.width / before.width - 2.).abs() < 0.001,
            "before={} after={}",
            before.width,
            after.width
        );
        assert!(after.parts.iter().all(|part| part.tab_width == 8));
    });
    // Check the same tab expansion used for shaped segments at a nonzero column.
    let (expanded, _) = crate::state::editor::expand_tabs_at("\tb", 1025, 8);
    assert_eq!(expanded, "       b");
}

#[gpui::test]
fn editorconfig_applies_in_an_untrusted_folder(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(
        cx,
        "",
        Some("[*]\nindent_style=space\nindent_size=6\n"),
        Settings::default(),
    );
    owner.update(&mut v, |view, cx| {
        let mut trust = FolderTrust::load(
            temp.path().canonicalize().unwrap(),
            temp.path().join("trust-store"),
        );
        trust.dont_trust();
        view.folder_trust = Some(trust);
        assert_eq!(view.server_trust(), Some(false));
        let doc = view.documents.active().unwrap();
        let (id, path) = (doc.id, doc.path.clone());
        view.documents.close(id);
        view.open_document(path, cx);
    });
    v.run_until_parked();
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "      ");
}

#[gpui::test]
fn history_reopen_resolves_editorconfig_before_the_first_edit(cx: &mut TestAppContext) {
    use crate::state::navigation::{Direction, Location};
    let (temp, owner, mut v) = setup(
        cx,
        "",
        Some("[*]\nindent_style=space\nindent_size=6\n"),
        Settings::default(),
    );
    let origin = owner.read_with(&v, |view, _| Location::active(&view.documents).unwrap());
    let path = temp.path().join("b.txt");
    std::fs::write(&path, "other").unwrap();
    owner.update(&mut v, |view, cx| view.open_document(path, cx));
    v.run_until_parked();
    owner.update(&mut v, |view, _| {
        let target = Location::active(&view.documents).unwrap();
        view.history.jumped(origin.clone(), target);
        let id = view
            .documents
            .tabs
            .iter()
            .find(|doc| doc.key() == Some(&origin.key))
            .unwrap()
            .id;
        view.documents.close(id);
    });
    v.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.navigate_history(Direction::Back, window, cx)
        });
    });
    v.run_until_parked();
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "      ");
}

#[gpui::test]
fn oversized_untrusted_editorconfig_falls_back_before_tab_allocation(cx: &mut TestAppContext) {
    let (temp, owner, mut v) = setup(
        cx,
        "",
        Some("[*]\nindent_style=space\nindent_size=4294967295\ntab_width=4294967295\n"),
        Settings {
            tab_size: 3,
            ..Default::default()
        },
    );
    owner.update(&mut v, |view, cx| {
        let mut trust = FolderTrust::load(
            temp.path().canonicalize().unwrap(),
            temp.path().join("trust-store"),
        );
        trust.dont_trust();
        view.folder_trust = Some(trust);
        assert_eq!(view.server_trust(), Some(false));
        let doc = view.documents.active().unwrap();
        let (id, path) = (doc.id, doc.path.clone());
        view.documents.close(id);
        view.open_document(path, cx);
    });
    v.run_until_parked();
    owner.read_with(&v, |view, _| {
        let doc = view.documents.active().unwrap();
        let indentation = doc.indentation(&view.settings);
        // Assert the boundary before pressing Tab, so the regression cannot allocate GiB.
        assert_eq!(indentation.tab_width, 3);
        assert_eq!(indentation.size, 3);
    });
    v.simulate_keystrokes("tab");
    assert_eq!(state(&owner, &v).0, "   ");
}

fn indentation_workbench(
    cx: &mut TestAppContext,
    name: &str,
    source: &str,
) -> (
    tempfile::TempDir,
    crate::refactor_test_support::Workbench,
    crate::state::documents::DocumentId,
) {
    let root = tempfile::tempdir().unwrap();
    let mut work = crate::refactor_test_support::Workbench::new(root.path(), cx);
    work.update(|view, _, _| view.prepare_python_scene_driver());
    let path = work.write(name, source);
    let id = work.open(&path);
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        view.select_at(source.len(), false, false, cx);
    });
    (root, work, id)
}

#[gpui::test]
fn a_typescript_document_is_unchanged_by_the_python_rule(cx: &mut TestAppContext) {
    let source = "function f():";
    let (_root, mut editor, id) = indentation_workbench(cx, "example.ts", source);
    editor.keys("enter");
    assert_eq!(editor.text(id), "function f():\n");
}

#[gpui::test]
fn python_enter_and_typed_colon_use_the_editor_setting(cx: &mut TestAppContext) {
    let source = "if ready:\n    else";
    let (_root, mut editor, id) = indentation_workbench(cx, "example.py", source);
    editor.update(|view, _, cx| {
        view.apply_settings(
            Ok(Settings {
                tab_size: 4,
                insert_spaces: true,
                ..Default::default()
            }),
            cx,
        );
    });
    editor.visual.simulate_input(":");
    assert_eq!(editor.text(id), "if ready:\nelse:");
    editor.keys("enter");
    assert_eq!(editor.text(id), "if ready:\nelse:\n    ");
}

#[gpui::test]
fn the_python_rule_is_off_while_text_is_marked(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let (_root, mut editor, id) = indentation_workbench(cx, "example.py", "if ready:\n    else");
    editor.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, ":", None, window, cx);
        view.replace_text_in_range(None, ":", window, cx);
    });
    assert_eq!(editor.text(id), "if ready:\n    else:");
    editor.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, " # tiếng Việt", None, window, cx);
        view.editor_command(crate::state::actions::ActionId::InsertNewline, window, cx);
        assert!(view.composition().is_some());
    });
    assert_eq!(editor.text(id), "if ready:\n    else:");
    editor.update(|view, window, cx| view.unmark_text(window, cx));
    assert_eq!(editor.text(id), "if ready:\n    else: # tiếng Việt");
    editor.read(|view, _| assert!(view.composition().is_none()));
}

#[gpui::test]
fn python_reindent_preserves_existing_levels(cx: &mut TestAppContext) {
    use crate::state::actions::ActionId;
    let source = "if ready:\n    if check:\n        run()\n";
    let (_root, mut editor, id) = indentation_workbench(cx, "example.py", source);
    editor.keys("cmd-a");
    editor.update(|view, window, cx| view.editor_command(ActionId::ReindentLines, window, cx));
    editor.settle();
    assert_eq!(editor.text(id), source);
}
