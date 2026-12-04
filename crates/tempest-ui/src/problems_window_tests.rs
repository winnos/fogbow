use gpui::{
    Entity, EntityInputHandler, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent, MouseUpEvent,
    TestAppContext, VisualTestContext,
};
use tempest_lsp::{
    diagnostics::{Batch, Diagnostic},
    lifecycle::{Encoding, ServerId, State},
    sync::{Position, Range},
};
use tempest_scopes::{BuiltIn, CONFIG_PATH, ScopeFile, ScopeRef};

use crate::{
    foundation::Foundation,
    input::tests::{setup, state},
    problems_window::ROWS_RENDERED,
    state::problems_window::Tab,
};

const SOURCE: &[u8] = b"abc\ndef\nghi\n";

fn load_scopes(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    root: &std::path::Path,
    scopes: serde_json::Value,
) {
    let config = root.join(CONFIG_PATH);
    std::fs::create_dir_all(config.parent().unwrap()).unwrap();
    std::fs::write(config, serde_json::json!({ "scopes": scopes }).to_string()).unwrap();
    let file = ScopeFile::load(root);
    owner.update(visual, |view, cx| view.install_scopes(file, &[], cx));
    visual.run_until_parked();
}

fn choose_scope(visual: &mut VisualTestContext, label: &str) {
    click(visual, "problems-scope", 1);
    visual.simulate_input(label);
    press(visual, "enter");
}

fn click(visual: &mut VisualTestContext, selector: &'static str, click_count: usize) {
    let position = visual.debug_bounds(selector).expect(selector).center();
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Default::default(),
        click_count,
    });
    visual.run_until_parked();
}

fn press(visual: &mut VisualTestContext, keys: &str) {
    visual.simulate_keystrokes(keys);
    visual.run_until_parked();
}

fn publish(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    rows: impl IntoIterator<Item = (usize, u32)>,
) {
    owner.update(visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let key = doc.key().unwrap().clone();
        let batch = Batch {
            server: ServerId(1),
            uri: tempest_lsp::sync::key_to_uri(&key).unwrap(),
            version: None,
            diagnostics: rows
                .into_iter()
                .enumerate()
                .map(|(index, (line, severity))| Diagnostic {
                    range: Range {
                        start: Position { line, character: 0 },
                        end: Position { line, character: 1 },
                    },
                    severity: Some(severity),
                    code: Some(index.into()),
                    source: Some("typescript".into()),
                    message: format!("Problem {index}"),
                    tags: Vec::new(),
                    data: None,
                })
                .collect(),
        };
        view.receive_diagnostics(
            key,
            batch,
            doc.version,
            doc.buffer.as_ref().unwrap().snapshot(),
            Encoding::Utf8,
        );
        cx.notify();
    });
    visual.run_until_parked();
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            assert!(view.composition().is_some());
        })
    });
    visual.run_until_parked();
}

#[gpui::test]
fn cmd_6_toggles_the_problems_window_and_focuses_it(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    press(&mut visual, "cmd-6");
    owner.read_with(&visual, |view, _| {
        assert!(view.problems_window_showing());
        assert!(view.action_context().problems_window_focused);
    });
    press(&mut visual, "cmd-6");
    owner.read_with(&visual, |view, _| {
        assert!(!view.problems_window_showing());
        assert!(view.action_context().editor_focused);
    });
}

#[gpui::test]
fn the_scope_button_is_shown_on_the_project_errors_tab_only(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    press(&mut visual, "cmd-6");
    assert!(visual.debug_bounds("problems-scope").is_none());
    click(&mut visual, "problems-project", 1);
    assert!(visual.debug_bounds("problems-scope").is_some());
    click(&mut visual, "problems-scope", 1);
    owner.read_with(&visual, |view, _| {
        let picker = view.scope_picker().unwrap();
        assert_eq!(picker.site, crate::scope_picker::Site::Problems);
        assert_eq!(picker.rows[0].label, "Project Files");
        assert!(picker.rows[0].checked);
    });
    press(&mut visual, "escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.action_context().problems_window_focused);
    });
    click(&mut visual, "problems-file", 1);
    assert!(visual.debug_bounds("problems-scope").is_none());
}

#[gpui::test]
fn the_project_tab_title_names_a_scope_other_than_project_files(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE);
    let name = "Source files for the components under active development";
    load_scopes(
        &owner,
        &mut visual,
        temp.path(),
        serde_json::json!([
            {"name": name, "pattern": "*.ts"}
        ]),
    );
    press(&mut visual, "cmd-6");
    click(&mut visual, "problems-project", 1);
    let selector =
        "problems-project-title-· Source files for the components under active development";
    assert!(visual.debug_bounds(selector).is_none());
    choose_scope(&mut visual, "Source files");
    let title = visual.debug_bounds(selector).unwrap();
    let label = visual.debug_bounds("problems-scope-label").unwrap();
    let max_width = visual.update(|_, cx| {
        let theme = cx.global::<crate::theme_adapter::ThemeAdapter>();
        crate::theme_adapter::length(theme.scales.metric.breadcrumbs_crumb_max_width)
    });
    assert!(title.size.width <= max_width);
    assert!(label.size.width <= max_width);
    choose_scope(&mut visual, "Project Files");
    assert!(visual.debug_bounds(selector).is_none());
}

#[gpui::test]
fn problems_fall_back_to_project_files_when_the_scope_is_deleted(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE);
    owner.update(&mut visual, |view, _| {
        view.canonical_file_operation_root = Some(temp.path().canonicalize().unwrap());
    });
    publish(&owner, &mut visual, [(1, 1)]);
    load_scopes(
        &owner,
        &mut visual,
        temp.path(),
        serde_json::json!([
            {"name": "Library", "pattern": "lib/**"}
        ]),
    );
    press(&mut visual, "cmd-6");
    click(&mut visual, "problems-project", 1);
    choose_scope(&mut visual, "Library");
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    load_scopes(&owner, &mut visual, temp.path(), serde_json::json!([]));
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.problems_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        );
    });
    assert!(visual.debug_bounds("problems-row-0").is_some());
}

#[gpui::test]
fn problems_fall_back_to_project_files_when_the_scope_becomes_invalid(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE);
    owner.update(&mut visual, |view, _| {
        view.canonical_file_operation_root = Some(temp.path().canonicalize().unwrap());
    });
    publish(&owner, &mut visual, [(1, 1)]);
    load_scopes(
        &owner,
        &mut visual,
        temp.path(),
        serde_json::json!([
            {"name": "Library", "pattern": "lib/**"}
        ]),
    );
    press(&mut visual, "cmd-6");
    click(&mut visual, "problems-project", 1);
    choose_scope(&mut visual, "Library");
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    load_scopes(
        &owner,
        &mut visual,
        temp.path(),
        serde_json::json!([
            {"name": "Library", "pattern": "lib/** && ("}
        ]),
    );
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.problems_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        );
    });
    assert!(visual.debug_bounds("problems-row-0").is_some());
}

#[gpui::test]
fn a_changed_files_scope_without_git_falls_back_to_project_files(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE);
    owner.update(&mut visual, |view, _| {
        view.canonical_file_operation_root = Some(temp.path().canonicalize().unwrap());
    });
    publish(&owner, &mut visual, [(1, 1)]);
    press(&mut visual, "cmd-6");
    click(&mut visual, "problems-project", 1);
    click(&mut visual, "problems-scope", 1);
    owner.read_with(&visual, |view, _| {
        let picker = view.scope_picker().unwrap();
        let row = picker
            .rows
            .iter()
            .find(|row| row.label == "Changed Files")
            .unwrap();
        assert!(!row.enabled);
        assert_eq!(row.reason, Some("No Git repository"));
    });
    press(&mut visual, "escape");
    owner.update(&mut visual, |view, cx| {
        view.set_problems_scope(ScopeRef::BuiltIn(BuiltIn::ChangedFiles), cx);
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.problems_window.scope,
            ScopeRef::BuiltIn(BuiltIn::ProjectFiles)
        );
    });
    assert!(visual.debug_bounds("problems-row-0").is_some());
    assert!(visual.debug_bounds("problems-project-empty").is_none());
}

#[gpui::test]
fn a_changed_files_scope_refilters_after_git_status_changes(cx: &mut TestAppContext) {
    use crate::state::{git::Ready, problems_window::ProblemNode};
    use tempest_git::{Entry, Head, Sequence};

    let (temp, owner, mut visual) = setup(cx, SOURCE);
    let root = temp.path().canonicalize().unwrap();
    publish(&owner, &mut visual, [(1, 1)]);
    let second = root.join("b.ts");
    std::fs::write(&second, SOURCE).unwrap();
    let snapshot = |path: &str| Ready {
        worktree: root.clone(),
        head: Head {
            branch: None,
            oid: None,
        },
        entries: vec![Entry::Untracked { path: path.into() }],
        sequence: Sequence::None,
    };
    owner.update(&mut visual, |view, cx| {
        view.canonical_file_operation_root = Some(root.clone());
        view.open_document(second, cx);
        assert!(view.apply_git_snapshot(Ok(snapshot("a.ts"))));
    });
    visual.run_until_parked();
    publish(&owner, &mut visual, [(1, 1)]);
    press(&mut visual, "cmd-6");
    click(&mut visual, "problems-project", 1);
    choose_scope(&mut visual, "Changed Files");
    let visible = |view: &Foundation| {
        let tree = view.problems_window.model.tree();
        tree.rows()
            .iter()
            .filter_map(|row| match tree.get(&row.key) {
                Some(ProblemNode::File { label, .. }) => Some(label.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(owner.read_with(&visual, |view, _| visible(view)), ["a.ts"]);
    owner.update(&mut visual, |view, cx| {
        assert!(view.apply_git_snapshot(Ok(snapshot("b.ts"))));
        cx.notify();
    });
    visual.run_until_parked();
    assert_eq!(owner.read_with(&visual, |view, _| visible(view)), ["b.ts"]);
}

#[gpui::test]
fn the_stripe_button_opens_problems(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    click(&mut visual, "stripe-problems", 1);
    assert!(visual.debug_bounds("dock-tab-problems").is_some());
    let right_stripe = visual.debug_bounds("stripe-right").unwrap();
    let editor = visual.debug_bounds("editor-column").unwrap();
    assert_eq!(editor.right(), right_stripe.left());
    let stripe_width = visual.update(|_, cx| {
        cx.global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .metric
            .stripe_width
    });
    assert_eq!(f32::from(right_stripe.size.width), stripe_width);
    owner.read_with(&visual, |view, _| assert!(view.problems_window_showing()));
}

#[gpui::test]
fn enter_f4_and_double_click_open_the_file_at_the_problem(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    publish(&owner, &mut visual, [(1, 1), (2, 2)]);
    press(&mut visual, "cmd-6 down enter");
    assert_eq!(state(&owner, &visual).1.head, 4);
    click(&mut visual, "problems-row-1", 1);
    press(&mut visual, "f4");
    assert_eq!(state(&owner, &visual).1.head, 8);
    click(&mut visual, "problems-row-0", 2);
    assert_eq!(state(&owner, &visual).1.head, 4);
    owner.read_with(&visual, |view, _| {
        assert!(view.action_context().editor_focused)
    });
}

#[gpui::test]
fn activating_a_problem_in_another_open_file_switches_tabs(cx: &mut TestAppContext) {
    let (temp, owner, mut visual) = setup(cx, SOURCE);
    publish(&owner, &mut visual, [(2, 1)]);
    let second = temp.path().join("b.ts");
    std::fs::write(&second, SOURCE).unwrap();
    owner.update(&mut visual, |view, cx| view.open_document(second, cx));
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "b.ts")
    });
    press(&mut visual, "cmd-6");
    click(&mut visual, "problems-project", 1);
    press(&mut visual, "down left");
    assert!(visual.debug_bounds("problems-row-1").is_none());
    press(&mut visual, "right down enter");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.documents.active().unwrap().name(), "a.ts")
    });
    assert_eq!(state(&owner, &visual).1.head, 8);
}

#[gpui::test]
fn rows_follow_a_publish_and_a_clear_while_the_window_stays_open(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    press(&mut visual, "cmd-6");
    assert!(visual.debug_bounds("problems-file-empty").is_some());
    publish(&owner, &mut visual, [(1, 1), (2, 2)]);
    assert!(visual.debug_bounds("problems-row-1").is_some());
    click(&mut visual, "problems-warnings", 1);
    assert!(visual.debug_bounds("problems-row-1").is_none());
    publish(&owner, &mut visual, []);
    assert!(visual.debug_bounds("problems-file-empty").is_some());
    owner.read_with(&visual, |view, _| assert!(view.problems_window_showing()));
}

#[gpui::test]
fn ten_thousand_rows_render_only_the_visible_window(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    publish(&owner, &mut visual, (0..10_000).map(|_| (1, 1)));
    ROWS_RENDERED.set(0);
    press(&mut visual, "cmd-6");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.problems_window.model.tree().len(), 10_000)
    });
    let painted = ROWS_RENDERED.get();
    assert!((1..200).contains(&painted), "{painted} rows were built");
    assert!(visual.debug_bounds("problems-row-0").is_some());
    assert!(visual.debug_bounds("problems-row-9999").is_none());
}

#[gpui::test]
fn the_selected_row_spans_the_full_width(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    publish(&owner, &mut visual, [(1, 1)]);
    press(&mut visual, "cmd-6 down");
    let row = visual.debug_bounds("problems-selected-row-0").unwrap();
    let list = visual.debug_bounds("problems-list").unwrap();
    assert_eq!(row.origin.x, list.origin.x);
    assert_eq!(row.size.width, list.size.width);
    visual.update(|window, cx| {
        let tint = crate::theme_adapter::color(
            cx.global::<crate::theme_adapter::ThemeAdapter>()
                .theme
                .color
                .fill_selected,
        );
        assert!(
            window.painted_quads().iter().any(|quad| {
                quad.background == tint.into() && quad.bounds == row.scale(window.scale_factor())
            }),
            "the full-width row must carry the selection fill"
        );
    });
}

#[gpui::test]
fn each_tab_shows_its_empty_message(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    press(&mut visual, "cmd-6");
    assert!(visual.debug_bounds("problems-file-empty").is_some());
    click(&mut visual, "problems-project", 1);
    assert!(visual.debug_bounds("problems-project-empty").is_some());
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.problems_window.model.tab, Tab::Project)
    });
}

#[gpui::test]
fn file_tab_waits_for_the_first_publish_even_when_it_is_empty(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    owner.update(&mut visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        view.lsp_attached.insert(doc.id, doc.key().unwrap().clone());
        view.lsp_status.state = Some(State::Starting);
        view.lsp_status.server = Some(ServerId(1));
        cx.notify();
    });
    press(&mut visual, "cmd-6");
    assert!(visual.debug_bounds("problems-waiting").is_some());
    publish(&owner, &mut visual, []);
    assert!(visual.debug_bounds("problems-waiting").is_none());
    assert!(visual.debug_bounds("problems-file-empty").is_some());
}

#[gpui::test]
fn opening_problems_commits_an_editor_composition_first(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    mark(&owner, &mut visual);
    press(&mut visual, "cmd-6");
    owner.read_with(&visual, |view, _| {
        assert!(view.composition().is_none());
        assert!(view.problems_window_showing());
    });
    assert_eq!(state(&owner, &visual).0, "tiếngabc\ndef\nghi\n");
}

#[gpui::test]
fn enter_escape_tab_while_composing_in_the_editor_never_reach_problems(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    publish(&owner, &mut visual, [(1, 1)]);
    press(&mut visual, "cmd-6 down escape");
    for key in ["enter", "escape", "tab"] {
        mark(&owner, &mut visual);
        let start = state(&owner, &visual);
        // The native IME supplies composition callbacks. Send only the key event,
        // without the test platform's synthetic newline or tab text insertion.
        visual.simulate_event(KeyDownEvent {
            keystroke: Keystroke {
                key: key.into(),
                key_char: None,
                modifiers: Default::default(),
            },
            is_held: false,
            prefer_character_input: false,
        });
        assert_eq!(
            state(&owner, &visual),
            start,
            "{key} edited the buffer or moved the caret"
        );
        owner.read_with(&visual, |view, _| {
            assert!(view.composition().is_some(), "{key} consumed the mark");
            assert!(view.problems_window_showing());
            assert!(view.action_context().editor_focused);
            assert!(view.problems_window.model.tree().selected().is_some());
        });
    }
}

#[gpui::test]
fn activating_a_problem_commits_the_editor_composition_before_moving_the_caret(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    publish(&owner, &mut visual, [(1, 1)]);
    press(&mut visual, "cmd-6 escape");
    mark(&owner, &mut visual);
    click(&mut visual, "problems-row-0", 2);
    let (text, caret) = state(&owner, &visual);
    assert_eq!(text, "tiếngabc\ndef\nghi\n");
    assert_eq!(caret.head, "tiếngabc\n".len());
    owner.read_with(&visual, |view, _| assert!(view.composition().is_none()));
}

#[gpui::test]
fn problems_window_showing_is_true_only_for_a_visible_dock_on_the_problems_tab(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    for (keys, showing) in [("cmd-6 cmd-6", false), ("cmd-4", false), ("cmd-6", true)] {
        press(&mut visual, keys);
        owner.read_with(&visual, |view, _| {
            assert_eq!(view.problems_window_showing(), showing);
        });
    }
}

#[gpui::test]
fn a_hidden_or_switched_away_problems_window_does_not_rebuild_or_take_keys(
    cx: &mut TestAppContext,
) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    press(&mut visual, "cmd-6");
    publish(&owner, &mut visual, [(1, 1)]);
    press(&mut visual, "down cmd-6");
    publish(&owner, &mut visual, [(1, 1), (2, 1)]);
    press(&mut visual, "enter");
    assert!(state(&owner, &visual).0.starts_with('\n'));

    click(&mut visual, "stripe-run", 1);
    publish(&owner, &mut visual, [(1, 1), (2, 1), (3, 1)]);
    press(&mut visual, "down");
    owner.read_with(&visual, |view, _| {
        assert!(!view.problems_window_showing());
        assert_eq!(view.problems_window.model.tree().len(), 1);
        assert_eq!(
            view.problems_window.model.tree().selected(),
            Some(&view.problems_window.model.tree().rows()[0].key)
        );
    });
}

fn showing_and_rows(owner: &Entity<Foundation>, visual: &VisualTestContext) -> (bool, usize) {
    owner.read_with(visual, |view, _| {
        (
            view.problems_window_showing(),
            view.problems_window.model.tree().len(),
        )
    })
}

#[gpui::test]
fn problems_moved_to_the_right_dock_follows_that_docks_visibility_and_maximize(
    cx: &mut TestAppContext,
) {
    use crate::state::dock::{Side, ToolWindowId};

    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.move_tool_window(ToolWindowId::Problems, Side::Right, window, cx)
        })
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Problems), Side::Right);
    });
    publish(&owner, &mut visual, [(1, 1)]);
    let (showing, rows) = showing_and_rows(&owner, &visual);
    assert!(showing, "Problems on the right dock is not showing");
    assert_eq!(rows, 1, "the right-dock Problems window did not rebuild");

    // A bottom window maximized over the editor hides the side docks.
    press(&mut visual, "cmd-4");
    owner.update(&mut visual, |view, cx| {
        view.dock.set_maximized(true);
        cx.notify();
    });
    visual.run_until_parked();
    publish(&owner, &mut visual, [(1, 1), (2, 1)]);
    assert_eq!(showing_and_rows(&owner, &visual), (false, rows));

    owner.update(&mut visual, |view, cx| {
        view.dock.set_maximized(false);
        cx.notify();
    });
    visual.run_until_parked();
    publish(&owner, &mut visual, [(1, 1), (2, 1), (0, 2)]);
    let (showing, restored) = showing_and_rows(&owner, &visual);
    assert!(showing);
    assert_eq!(restored, 3);

    // Hiding every tool window hides Problems; restoring brings it back.
    owner.update(&mut visual, |view, cx| {
        view.dock.toggle_all(&mut view.focus, |_| true);
        cx.notify();
    });
    assert!(!showing_and_rows(&owner, &visual).0);
    owner.update(&mut visual, |view, cx| {
        view.dock.toggle_all(&mut view.focus, |_| true);
        cx.notify();
    });
    assert!(showing_and_rows(&owner, &visual).0);
}

#[gpui::test]
fn problems_on_a_maximized_bottom_dock_is_still_showing(cx: &mut TestAppContext) {
    let (_temp, owner, mut visual) = setup(cx, SOURCE);
    press(&mut visual, "cmd-6");
    owner.update(&mut visual, |view, cx| {
        view.dock.set_maximized(true);
        cx.notify();
    });
    visual.run_until_parked();
    publish(&owner, &mut visual, [(1, 1)]);
    let (showing, rows) = showing_and_rows(&owner, &visual);
    assert!(owner.read_with(&visual, |view, _| view.dock.maximized()));
    assert!(showing);
    assert_eq!(rows, 1);
}
