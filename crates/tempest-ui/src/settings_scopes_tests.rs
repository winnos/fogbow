use std::{fs, os::unix::fs::symlink, time::Duration};

use gpui::{EntityInputHandler, TestAppContext};
use tempest_git::{Entry, Head, Sequence};
use tempest_scopes::{BuiltIn, CONFIG_PATH, Scope, ScopeFile, TESTS_PATTERN};

use crate::{
    foundation::Foundation,
    refactor_test_support::Workbench,
    settings_scopes::built_in_description,
    state::{
        git::Ready,
        scopes::{Field, Focus, ScopeSettings},
        settings_dialog::Page,
    },
    theme_adapter::{ThemeAdapter, length},
};

const RULES: &str =
    r#"{"scopes":[{"name":"Source","pattern":"src/**"},{"name":"Notes","pattern":"*.md"}]}"#;
const EMPTY_FILE: &str = r#"{"scopes":[]}"#;
const FIRST_USER: usize = BuiltIn::ALL.len();

struct Project {
    work: Workbench,
    _root: tempfile::TempDir,
}

impl Project {
    fn new(cx: &mut TestAppContext, source: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(CONFIG_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
        let work = Workbench::new(root.path(), cx);
        Self { work, _root: root }
    }

    fn open(&mut self, page: Page) {
        self.work
            .update(|view, window, cx| view.open_settings_dialog(page, window, cx));
        self.work.settle();
    }

    fn scopes(cx: &mut TestAppContext, source: &str) -> Self {
        let mut project = Self::new(cx, source);
        project.open(Page::Scopes);
        assert!(project.work.bounds("settings-scopes-page").is_some());
        project
    }
}

fn model(view: &Foundation) -> &ScopeSettings {
    view.scope_settings().unwrap()
}

fn focus(work: &Workbench) -> Focus {
    work.read(|view, _| model(view).focus)
}

fn edit(work: &mut Workbench, selector: &'static str, text: &str) {
    work.click(selector);
    work.keys("home shift-end");
    work.update(|view, window, cx| view.replace_text_in_range(None, text, window, cx));
    work.settle();
}

#[gpui::test]
fn scopes_is_a_leaf_after_code_vision(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, RULES);
    project.open(Page::Debugger);
    let sidebar_row = project.work.bounds("settings-scopes").unwrap();
    let vision = project.work.bounds("settings-code-vision").unwrap();
    let frameworks = project.work.bounds("settings-frameworks").unwrap();
    assert!(project.work.bounds("settings-scopes-group").is_none());
    assert_eq!(vision.bottom(), sidebar_row.top());
    assert_eq!(sidebar_row.bottom(), frameworks.top());
    project.work.click("settings-scopes");
    assert!(project.work.bounds("settings-scopes-page").is_some());
}

#[gpui::test]
fn built_ins_are_listed_read_only_and_tests_shows_its_pattern(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    for (row, selector) in [
        "scope-row-0",
        "scope-row-1",
        "scope-row-2",
        "scope-row-3",
        "scope-row-4",
    ]
    .into_iter()
    .enumerate()
    {
        project.work.click(selector);
        assert_eq!(project.work.read(|view, _| model(view).selected), Some(row));
        assert!(project.work.bounds("scope-built-in-description").is_some());
        assert!(project.work.bounds("scope-editor").is_none());
        project.work.click("scope-duplicate");
        project.work.click("scope-remove");
        assert_eq!(project.work.read(|view, _| model(view).drafts.len()), 2);
    }
    assert_eq!(built_in_description(BuiltIn::Tests), TESTS_PATTERN);
}

#[gpui::test]
fn add_duplicate_and_remove_update_the_list(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    project.work.click("scope-row-5");
    project.work.click("scope-duplicate");
    project.work.read(|view, _| {
        assert_eq!(model(view).selected_user().unwrap().name(), "Source copy");
        assert_eq!(model(view).drafts.len(), 3);
    });
    project.work.click("scope-remove");
    assert_eq!(project.work.read(|view, _| model(view).drafts.len()), 2);
    project.work.click("scope-add");
    project.work.read(|view, _| {
        assert_eq!(model(view).drafts.len(), 3);
        assert_eq!(model(view).selected_user().unwrap().name(), "New scope");
    });
    assert!(project.work.bounds("scope-row-7").is_some());
}

#[gpui::test]
fn the_empty_user_section_shows_its_message(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, EMPTY_FILE);
    assert!(project.work.bounds("scope-empty").is_some());
    assert!(project.work.bounds("scope-row-4").is_some());
    project.work.click("scope-add");
    assert!(project.work.bounds("scope-empty").is_none());
}

#[gpui::test]
fn a_thousand_scopes_render_only_visible_rows(cx: &mut TestAppContext) {
    let scopes: Vec<_> = (0..1000)
        .map(|index| serde_json::json!({"name": format!("Scope {index}"), "pattern": "src/**"}))
        .collect();
    let mut project = Project::scopes(cx, &serde_json::json!({"scopes": scopes}).to_string());
    assert_eq!(project.work.read(|view, _| model(view).drafts.len()), 1000);
    assert!(project.work.bounds("scope-row-5").is_some());
    assert!(project.work.bounds("scope-row-100").is_none());
    assert!(project.work.bounds("scope-row-1004").is_none());
}

#[gpui::test]
fn adding_to_a_thousand_scopes_scrolls_the_new_row_into_view(cx: &mut TestAppContext) {
    let scopes: Vec<_> = (0..1000)
        .map(|index| serde_json::json!({"name": format!("Scope {index}"), "pattern": "src/**"}))
        .collect();
    let mut project = Project::scopes(cx, &serde_json::json!({"scopes": scopes}).to_string());
    assert!(project.work.bounds("scope-row-1005").is_none());
    project.work.click("scope-add");
    project.work.read(|view, _| {
        assert_eq!(model(view).selected, Some(FIRST_USER + 1000));
        assert_eq!(model(view).selected_user().unwrap().name(), "New scope");
    });
    assert!(project.work.bounds("scope-row-1005").is_some());
    assert!(project.work.bounds("scope-row-5").is_none());
    project.work.click("scope-row-1005");
    project.work.keys("up");
    assert!(project.work.bounds("scope-row-1004").is_some());
}

#[gpui::test]
fn an_invalid_scope_row_keeps_its_name_visible(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, r#"{"scopes":[{"name":"Broken","pattern":"src/**"}]}"#);
    let work = &mut project.work;
    work.click("scope-row-5");
    let valid_name = work.bounds("scope-row-5-name-Broken").unwrap();
    edit(work, "scope-pattern", "src/** && (");
    let invalid_name = work.bounds("scope-row-5-name-Broken").unwrap();
    let error = work.bounds("scope-row-pattern-error-5").unwrap();
    assert_eq!(
        invalid_name.size.width, valid_name.size.width,
        "the invalid pattern must leave the full scope name visible"
    );
    assert!(invalid_name.right() <= error.left());
}

#[gpui::test]
fn the_scopes_list_matches_the_settings_page_list_width(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    let work = &mut project.work;
    let row = work.bounds("scope-row-0").unwrap();
    let sidebar = work.bounds("settings-page-list").unwrap();
    let border = work.read(|_, cx| length(cx.global::<ThemeAdapter>().scales.border.hairline));
    assert_eq!(row.size.width + border * 2., sidebar.size.width);
}

#[gpui::test]
fn an_invalid_pattern_shows_column_n_and_blocks_apply(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    project.work.click("scope-row-5");
    edit(&mut project.work, "scope-pattern", "src/** && (");
    assert!(project.work.bounds("scope-pattern-error").is_some());
    project.work.read(|view, _| {
        let settings = model(view);
        assert!(
            settings
                .selected_error(Field::Pattern)
                .unwrap()
                .starts_with("Column 12:")
        );
        assert!(!settings.can_apply());
    });
    project.work.click("scope-apply");
    assert_eq!(
        fs::read_to_string(project.work.root.join(CONFIG_PATH)).unwrap(),
        RULES
    );
}

#[gpui::test]
fn apply_refused_selects_the_first_invalid_scope(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    project.work.click("scope-row-5");
    edit(&mut project.work, "scope-name", "Tests");
    project.work.click("scope-row-6");
    edit(&mut project.work, "scope-pattern", "!");
    project.work.keys("enter");
    assert_eq!(
        project.work.read(|view, _| model(view).selected),
        Some(FIRST_USER)
    );
    assert!(project.work.bounds("scope-name-error").is_some());
    assert_eq!(
        fs::read_to_string(project.work.root.join(CONFIG_PATH)).unwrap(),
        RULES
    );
}

#[gpui::test]
fn apply_writes_the_file_and_reloads_the_registry(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, EMPTY_FILE);
    let scope = Scope {
        name: "src không test".into(),
        pattern: "src/** && !**/*.spec.ts".into(),
    };
    project.work.click("scope-add");
    edit(&mut project.work, "scope-name", &scope.name);
    edit(&mut project.work, "scope-pattern", &scope.pattern);
    project.work.click("scope-apply");
    let saved = ScopeFile::load(&project.work.root).unwrap();
    assert_eq!(saved.scopes()[0].scope, scope);
    project.work.read(|view, _| {
        assert_eq!(view.scopes.users[0].scope, scope);
        assert!(!model(view).can_apply());
    });
    project.work.keys("escape");
    project.open(Page::Scopes);
    assert_eq!(
        project.work.read(|view, _| model(view).drafts[0].name()),
        scope.name
    );
}

#[gpui::test]
fn the_page_is_editable_in_an_untrusted_project(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, EMPTY_FILE);
    let support = tempfile::tempdir().unwrap();
    project
        .work
        .update(|view, _, cx| view.begin_folder_trust(support.path().to_owned(), cx));
    project.work.settle();
    project.work.update(|view, _, cx| {
        assert!(view.trust_dialog_visible());
        view.answer_folder_trust(false, cx);
    });
    project.open(Page::Scopes);
    project.work.click("scope-add");
    edit(&mut project.work, "scope-name", "Untrusted but editable");
    project.work.click("scope-apply");
    project.work.read(|view, _| {
        assert_eq!(view.server_trust(), Some(false));
        assert_eq!(view.scopes.users[0].scope.name, "Untrusted but editable");
    });
    assert_eq!(
        ScopeFile::load(&project.work.root).unwrap().scopes()[0]
            .scope
            .name,
        "Untrusted but editable",
    );
}

#[gpui::test]
fn an_unparsable_file_shows_its_error_and_no_form(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, r#"{"scopes": false}"#);
    assert!(project.work.bounds("scope-file-error").is_some());
    assert!(project.work.bounds("scope-editor").is_none());
    assert!(project.work.bounds("scope-add").is_none());
    project.work.read(|view, _| {
        assert!(
            view.scopes
                .file_error
                .as_deref()
                .unwrap()
                .contains("Expected an array")
        );
    });
}

#[gpui::test]
fn a_file_changed_on_disk_refuses_apply(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    project.work.click("scope-row-5");
    edit(&mut project.work, "scope-name", "Local");
    fs::write(project.work.root.join(CONFIG_PATH), EMPTY_FILE).unwrap();
    project.work.click("scope-apply");
    assert!(project.work.bounds("scope-write-error").is_some());
    project.work.read(|view, _| {
        assert!(
            model(view)
                .write_error
                .as_deref()
                .unwrap()
                .contains("changed on disk")
        );
    });
    assert_eq!(
        fs::read_to_string(project.work.root.join(CONFIG_PATH)).unwrap(),
        EMPTY_FILE
    );
}

#[gpui::test]
fn tab_moves_between_name_and_pattern(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    project.work.click("scope-row-5");
    for (key, expected) in [
        ("tab", Focus::Field(Field::Name)),
        ("tab", Focus::Field(Field::Pattern)),
        ("tab", Focus::List),
        ("shift-tab", Focus::Field(Field::Pattern)),
        ("shift-tab", Focus::Field(Field::Name)),
    ] {
        project.work.keys(key);
        assert_eq!(focus(&project.work), expected);
    }
}

#[gpui::test]
fn name_and_pattern_telex_enter_escape_tab_while_composing(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    let work = &mut project.work;
    work.click("scope-row-5");
    for (selector, field) in [
        ("scope-name", Field::Name),
        ("scope-pattern", Field::Pattern),
    ] {
        work.click(selector);
        for key in ["escape", "enter", "tab"] {
            let before = work.read(|view, _| view.text_target().unwrap().buffer.serialize());
            work.keys("home shift-end");
            work.mark("tie");
            work.mark("tiếng");
            work.update(|view, window, cx| {
                assert_eq!(view.marked_text_range(window, cx), Some(0..5), "{field:?}");
                assert_eq!(view.text_target().unwrap().text(), "tiếng");
                assert_eq!(view.text_target().unwrap().buffer.serialize(), before);
            });
            work.keys(key);
            work.read(|view, _| {
                let input = view.text_target().unwrap();
                assert!(input.composition().is_none(), "{field:?} {key}");
                assert_eq!(
                    input.text(),
                    if key == "escape" {
                        before.as_str()
                    } else {
                        "tiếng"
                    }
                );
                assert_eq!(model(view).focus, Focus::Field(field));
                assert_eq!(model(view).selected, Some(FIRST_USER));
            });
            assert_eq!(
                fs::read_to_string(work.root.join(CONFIG_PATH)).unwrap(),
                RULES
            );
        }
    }
}

#[gpui::test]
fn escape_without_marked_text_closes_the_dialog(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    project.work.click("scope-row-5");
    project.work.keys("tab escape");
    assert!(project.work.read(|view, _| view.settings_dialog.is_none()));
}

#[gpui::test]
fn up_and_down_while_composing_keep_the_scope(cx: &mut TestAppContext) {
    let mut project = Project::scopes(cx, RULES);
    let work = &mut project.work;
    work.click("scope-row-5");
    for selector in ["scope-name", "scope-pattern"] {
        work.click(selector);
        work.mark("tiếng");
        work.keys("up down");
        work.read(|view, _| {
            assert_eq!(model(view).selected, Some(FIRST_USER));
            assert!(view.text_target().unwrap().composition().is_some());
        });
    }
}

fn preview_project(cx: &mut TestAppContext) -> Project {
    let project = Project::new(cx, RULES);
    fs::create_dir(project.work.root.join("src")).unwrap();
    for path in ["src/main.ts", "src/main.test.ts", "README.md"] {
        project.work.write(path, "");
    }
    project
}

fn advance_preview(work: &mut Workbench, ms: u64) {
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(ms));
    work.settle();
}

fn preview_message(work: &Workbench) -> Option<String> {
    work.read(|view, _| view.scope_host.preview.state.message())
}

fn assert_count(work: &mut Workbench, expected: &str) {
    assert_eq!(preview_message(work).as_deref(), Some(expected));
    assert!(work.bounds("scope-preview").is_some());
    assert!(!work.read(|view, _| view.scope_host.preview.task_pending()));
}

#[gpui::test]
fn the_count_appears_after_the_debounce_and_names_the_project_total(cx: &mut TestAppContext) {
    let mut project = preview_project(cx);
    project.open(Page::Scopes);
    let work = &mut project.work;
    work.click("scope-row-5");
    advance_preview(work, 150);
    edit(work, "scope-pattern", "*.md");
    assert_eq!(preview_message(work).as_deref(), Some("Counting…"));
    advance_preview(work, 149);
    assert_eq!(preview_message(work).as_deref(), Some("Counting…"));
    advance_preview(work, 1);
    assert_count(work, "Matches 1 of 4 project files");
}

#[gpui::test]
fn marked_text_does_not_start_a_count(cx: &mut TestAppContext) {
    let mut project = preview_project(cx);
    project.open(Page::Scopes);
    let work = &mut project.work;
    work.click("scope-row-5");
    advance_preview(work, 150);
    for field in ["scope-name", "scope-pattern"] {
        work.click(field);
        work.keys("home shift-end");
        work.mark("tie");
        work.mark("tiếng");
        advance_preview(work, 150);
        assert_count(work, "Matches 2 of 4 project files");
        assert!(work.read(|view, _| view.text_target().unwrap().composition().is_some()));
        work.keys("escape");
    }
    work.keys("home shift-end");
    work.mark("*.md");
    work.keys("tab");
    assert_eq!(preview_message(work).as_deref(), Some("Counting…"));
    advance_preview(work, 150);
    assert_count(work, "Matches 1 of 4 project files");
}

#[gpui::test]
fn a_newer_edit_discards_the_older_count(cx: &mut TestAppContext) {
    let mut project = preview_project(cx);
    project.open(Page::Scopes);
    let work = &mut project.work;
    work.click("scope-row-5");
    edit(work, "scope-pattern", "*.md");
    advance_preview(work, 75);
    edit(work, "scope-pattern", "**");
    advance_preview(work, 75);
    assert_eq!(preview_message(work).as_deref(), Some("Counting…"));
    advance_preview(work, 75);
    assert_count(work, "Matches 4 of 4 project files");
}

#[gpui::test]
fn an_invalid_pattern_shows_no_count(cx: &mut TestAppContext) {
    let mut project = preview_project(cx);
    project.open(Page::Scopes);
    let work = &mut project.work;
    work.click("scope-row-5");
    advance_preview(work, 150);
    assert_count(work, "Matches 2 of 4 project files");
    edit(work, "scope-pattern", "!");
    advance_preview(work, 150);
    assert!(work.bounds("scope-pattern-error").is_some());
    assert!(work.bounds("scope-preview").is_none());
    assert_eq!(preview_message(work), None);
    assert!(!work.read(|view, _| view.scope_host.preview.task_pending()));
}

#[gpui::test]
fn built_ins_show_their_counts(cx: &mut TestAppContext) {
    let mut project = preview_project(cx);
    for file in ["src/main.ts", "src/main.test.ts"] {
        project.work.open(&project.work.root.join(file));
    }
    let root = project.work.root.clone();
    project.work.update(|view, _, _| {
        assert!(view.apply_git_snapshot(Ok(Ready {
            worktree: root,
            head: Head {
                branch: None,
                oid: None
            },
            entries: vec![Entry::Untracked {
                path: "README.md".into()
            }],
            sequence: Sequence::None,
        })));
    });
    project.open(Page::Scopes);
    let work = &mut project.work;
    for (selector, expected) in [
        ("scope-row-0", "Matches 4 of 4 project files"),
        ("scope-row-1", "Matches 2 of 4 project files"),
        ("scope-row-2", "Matches 1 of 4 project files"),
        ("scope-row-3", "Matches 1 of 4 project files"),
        ("scope-row-4", "Matches 1 of 4 project files"),
    ] {
        work.click(selector);
        advance_preview(work, 150);
        assert_count(work, expected);
    }
}

#[gpui::test]
fn changed_files_preview_counts_a_decomposed_modified_path(cx: &mut TestAppContext) {
    use tempest_git::Change;
    use unicode_normalization::UnicodeNormalization;

    let mut project = Project::new(cx, RULES);
    let composed = "ghi-chú.md";
    let decomposed: String = composed.nfd().collect();
    project.work.write(&decomposed, "needle");
    let root = project.work.root.canonicalize().unwrap();
    project.work.update(|view, _, _| {
        assert!(view.apply_git_snapshot(Ok(Ready {
            worktree: root,
            head: Head {
                branch: None,
                oid: None
            },
            entries: vec![Entry::Tracked {
                path: composed.into(),
                orig_path: None,
                index: Change::Unmodified,
                worktree: Change::Modified,
            }],
            sequence: Sequence::None,
        })));
    });
    project.open(Page::Scopes);
    let work = &mut project.work;
    work.click("scope-row-3");
    advance_preview(work, 150);
    assert_count(work, "Matches 1 of 2 project files");
}

#[gpui::test]
fn the_preview_counts_files_when_quick_open_refuses_a_symlinked_root(cx: &mut TestAppContext) {
    let mut project = preview_project(cx);
    let work = &mut project.work;
    let alias = tempfile::tempdir().unwrap();
    let link = alias.path().join("project");
    symlink(&work.root, &link).unwrap();
    work.update(|view, _, cx| view.open_project(link, cx));
    work.settle();
    work.update(|view, window, cx| {
        assert!(view.quick_open_index.is_none());
        view.open_settings_dialog(Page::Scopes, window, cx);
        view.sync_scope_preview(cx);
        assert!(view.quick_open_index.is_none());
        assert!(view.scope_host.preview.state.is_counting());
    });
    work.settle();
    advance_preview(work, 150);
    assert_count(work, "Matches 4 of 4 project files");
    work.update(|view, window, cx| view.open_quick_open(window, cx));
    work.settle();
    assert!(
        work.read(|view, _| view.quick_open_index.is_none()),
        "Quick Open must keep refusing a symlinked root"
    );
}
