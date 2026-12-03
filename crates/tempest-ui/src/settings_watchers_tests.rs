use std::{fs, path::Path};

use gpui::{EntityInputHandler, TestAppContext};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};
use tempest_text::{Buffer, SelectionSet};
use tempest_watchers::RuleFile;

use crate::{
    actions,
    foundation::Foundation,
    refactor_test_support::Workbench,
    state::{
        settings_watchers::{Field, Focus, WatcherSettings},
        trust::FolderTrust,
    },
};

const CONFIG: &str = ".tempest/watchers.json";
const RULES: &str = r#"{
  // Watcher settings preserve this comment.
  "watchers": [
    { "name": "Compile SCSS", "files": ["**/*.scss"], "program": "/usr/bin/true" },
    { "name": "Lint", "files": ["**/*.scss"], "program": "/usr/bin/true", "enabled": false },
  ],
}
"#;

struct Project {
    _root: tempfile::TempDir,
    _support: tempfile::TempDir,
    work: Workbench,
}

impl Project {
    fn new(cx: &mut TestAppContext, source: &str, trusted: bool, engine: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let support = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join(".tempest")).unwrap();
        fs::write(root.path().join(CONFIG), source).unwrap();
        if engine {
            fs::write(root.path().join("new.txt"), "original\n").unwrap();
            cx.executor().allow_parking();
        }
        let mut work = Workbench::new(root.path(), cx);
        work.update(|view, _, cx| {
            if !engine {
                view.prepare_frameworks_scene_driver();
            }
            let mut trust =
                FolderTrust::load(view.project_root.clone().unwrap(), support.path().into());
            if trusted {
                let (persisted, result) = trust.persist();
                result.unwrap();
                trust = persisted;
            } else {
                trust.dont_trust();
            }
            view.folder_trust = Some(trust);
            cx.notify();
        });
        work.visual.dispatch_action(actions::FileWatchersSettings);
        work.settle();
        assert!(work.bounds("settings-file-watchers-page").is_some());
        Self {
            _root: root,
            _support: support,
            work,
        }
    }
}

fn model(view: &Foundation) -> &WatcherSettings {
    view.settings_dialog
        .as_ref()
        .unwrap()
        .watchers
        .as_ref()
        .unwrap()
}

fn focus(work: &Workbench) -> Focus {
    work.read(|view, _| model(view).focus)
}

fn select_first(work: &mut Workbench) {
    work.click("watcher-rule-0");
    assert!(work.bounds("watcher-editor").is_some());
}

fn update_field(work: &mut Workbench, field: Field, text: &str) {
    work.update(|view, _, cx| {
        let model = view
            .settings_dialog
            .as_mut()
            .unwrap()
            .watchers
            .as_mut()
            .unwrap();
        model.focus = Focus::Field(field);
        let input = model.input_mut().unwrap();
        input.buffer = Buffer::new(text);
        input.selections = SelectionSet::caret(text.len());
        cx.notify();
    });
    work.settle();
}

#[gpui::test]
fn the_page_is_the_last_group(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    let frameworks = work.bounds("settings-frameworks").unwrap();
    let tools = work.bounds("settings-tools-group").unwrap();
    let watchers = work.bounds("settings-file-watchers").unwrap();
    assert!(frameworks.bottom() <= tools.top());
    assert_eq!(tools.bottom(), watchers.top());
    work.click("settings-frameworks");
    work.click("settings-file-watchers");
    assert!(work.bounds("settings-file-watchers-page").is_some());
}

#[gpui::test]
fn add_duplicate_and_remove_update_the_list(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    work.click("watcher-duplicate");
    assert_eq!(
        work.read(|view, _| model(view).selected().unwrap().name()),
        "Compile SCSS copy"
    );
    work.click("watcher-remove");
    assert_eq!(work.read(|view, _| model(view).drafts.len()), 2);
    work.click("watcher-add");
    work.read(|view, _| {
        let model = model(view);
        assert_eq!(model.drafts.len(), 3);
        let draft = model.selected().unwrap();
        assert_eq!(draft.name(), "New watcher");
        assert!(!draft.rule.auto_save);
    });
}

#[gpui::test]
fn a_thousand_rules_render_only_visible_rows(cx: &mut TestAppContext) {
    let rules = (0..1000)
        .map(|index| format!(r#"{{"name":"Rule {index}","files":["*.scss"],"program":"tool"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, &format!(r#"{{"watchers":[{rules}]}}"#), false, false);
    assert_eq!(work.read(|view, _| model(view).drafts.len()), 1000);
    assert!(work.bounds("watcher-rule-0").is_some());
    assert!(work.bounds("watcher-rule-100").is_none());
    assert!(work.bounds("watcher-rule-999").is_none());
}

#[gpui::test]
fn each_validation_message_blocks_apply(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    let path = work.root.join(CONFIG);
    for (field, value, expected) in [
        (Field::Name, "", "Enter a watcher name"),
        (Field::Name, "Lint", "already uses this name"),
        (Field::Files, "[", "glob"),
        (Field::Exclude, "[", "glob"),
        (Field::Program, "", "Enter a program"),
        (Field::Arguments, "'", "Close the quote"),
        (Field::Debounce, "ms", "Enter a whole number"),
        (Field::Filter, "$NOPE$", "Unknown output placeholder"),
    ] {
        let before = work.read(|view, _| {
            model(view).selected().unwrap().form.as_ref().unwrap()[field as usize].text()
        });
        update_field(&mut work, field, value);
        work.read(|view, _| {
            let settings = model(view);
            let errors = settings.selected_errors();
            assert!(!settings.can_apply());
            assert!(errors[field as usize].as_ref().unwrap().contains(expected));
        });
        assert!(work.bounds("watcher-settings-error").is_some());
        work.click("watcher-apply");
        assert_eq!(fs::read_to_string(&path).unwrap(), RULES);
        update_field(&mut work, field, &before);
    }
}

#[gpui::test]
fn apply_writes_and_the_engine_reloads(cx: &mut TestAppContext) {
    use crate::state::runs::{Identity, State};
    use tempest_process::ExitStatus;

    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, true);
    work.until("watcher engine did not load", |work| {
        work.read(|view, _| view.file_watchers.state.rules.len() == 2)
    });
    work.click("watcher-add");
    update_field(&mut work, Field::Name, "Check new files");
    update_field(&mut work, Field::Files, "*.txt");
    update_field(&mut work, Field::Program, "/usr/bin/true");
    work.click("watcher-apply");
    let written = fs::read_to_string(work.root.join(CONFIG)).unwrap();
    assert!(written.starts_with(RULES.strip_suffix("  ],\n}\n").unwrap()));
    let file = RuleFile::load(&work.root).unwrap();
    assert_eq!(file.rules()[2].name, "Check new files");
    assert!(!file.rules()[2].auto_save);
    work.update(|view, _, _| {
        view.file_watchers_project_event(ProjectEvent::Changes(vec![ProjectChange {
            path: Path::new(CONFIG).into(),
            kind: ChangeKind::Changed,
        }]));
    });
    work.until("watcher engine did not reload", |work| {
        work.read(|view, _| {
            view.file_watchers
                .state
                .rules
                .last()
                .is_some_and(|rule| rule.name == "Check new files")
        })
    });
    work.keys("escape");
    let id = work.open(&work.root.join("new.txt"));
    work.keys("end x");
    work.update(|view, _, cx| view.save_document(id, cx));
    work.until("the next save did not run the newly added rule", |work| {
        work.read(|view, _| {
            view.runs.model.entries().iter().any(|run| {
                run.identity == Identity::Watcher("Check new files".into())
                    && run.state == State::Exited(ExitStatus::Code(0))
            })
        })
    });
}

#[gpui::test]
fn the_page_is_read_only_when_untrusted(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, false, false);
    select_first(&mut work);
    work.click("watcher-name");
    work.mark("tiếng");
    work.click("watcher-add");
    work.click("watcher-rule-enable-0");
    work.read(|view, _| {
        assert!(view.text_target().is_none());
        assert_eq!(model(view).drafts.len(), 2);
        assert!(model(view).drafts[0].rule.enabled);
    });
    assert_eq!(fs::read_to_string(work.root.join(CONFIG)).unwrap(), RULES);
}

#[gpui::test]
fn an_unparsable_file_shows_its_error_and_no_form(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, "{\n  \"watchers\": +\n}", true, false);
    assert!(work.bounds("watcher-settings-error").is_some());
    assert!(work.bounds("watcher-editor").is_none());
    assert!(work.bounds("watcher-add").is_none());
    assert!(work.read(|view, _| {
        model(view)
            .loaded
            .as_ref()
            .err()
            .unwrap()
            .contains(".tempest/watchers.json:2:")
    }));
}

#[gpui::test]
fn tab_moves_between_fields(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    for field in Field::ALL {
        work.keys("tab");
        assert_eq!(focus(&work), Focus::Field(field));
    }
    work.keys("tab");
    assert_eq!(focus(&work), Focus::List);
    work.keys("shift-tab");
    assert_eq!(focus(&work), Focus::Field(Field::Filter));
}

#[gpui::test]
fn each_field_telex_enter_escape_tab_while_composing(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    for field in Field::ALL {
        work.keys("tab");
        for key in ["escape", "enter", "tab"] {
            assert_eq!(focus(&work), Focus::Field(field));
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
            });
            assert_eq!(fs::read_to_string(work.root.join(CONFIG)).unwrap(), RULES);
        }
    }
}

#[gpui::test]
fn escape_without_marked_text_closes_the_dialog(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    work.keys("tab escape");
    assert!(work.read(|view, _| view.settings_dialog.is_none()));
}

#[gpui::test]
fn space_in_a_text_field_types_a_space(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    work.keys("tab end space");
    work.read(|view, _| {
        assert_eq!(view.text_target().unwrap().text(), "Compile SCSS ");
        assert!(model(view).drafts[0].rule.enabled);
    });
}

#[gpui::test]
fn up_and_down_while_composing_keep_the_rule(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    work.keys("tab");
    work.mark("tiếng");
    work.keys("down up");
    work.read(|view, _| {
        assert_eq!(model(view).selected, Some(0));
        assert_eq!(
            view.text_target().unwrap().composition().unwrap().text,
            "tiếng"
        );
    });
}

#[gpui::test]
fn the_list_keys_act_only_when_the_list_has_focus(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    work.keys("down space");
    assert_eq!(work.read(|view, _| model(view).selected), None);
    select_first(&mut work);
    work.keys("down space");
    work.read(|view, _| {
        assert_eq!(model(view).selected, Some(1));
        assert!(model(view).drafts[1].rule.enabled);
    });
}

#[gpui::test]
fn an_argument_with_a_semicolon_round_trips_unchanged(cx: &mut TestAppContext) {
    let source = RULES.replace(
        "\"name\": \"Compile SCSS\"",
        r#""name": "Compile SCSS", "args": ["--define=a;b", "", "a b"]"#,
    );
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, &source, true, false);
    select_first(&mut work);
    update_field(&mut work, Field::Name, "Compile styles");
    work.keys("enter");
    let saved = RuleFile::load(&work.root).unwrap();
    assert_eq!(saved.rules()[0].args, ["--define=a;b", "", "a b"]);
    assert_eq!(saved.rules()[0].name, "Compile styles");
}

#[gpui::test]
fn a_glob_with_a_semicolon_opens_read_only(cx: &mut TestAppContext) {
    let source = RULES.replace("**/*.scss", "**/semi;colon.scss");
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, &source, true, false);
    select_first(&mut work);
    work.click("watcher-name");
    work.click("watcher-remove");
    work.read(|view, _| {
        assert!(model(view).drafts[0].read_only);
        assert!(view.text_target().is_none());
        assert_eq!(model(view).drafts.len(), 2);
    });
    assert_eq!(fs::read_to_string(work.root.join(CONFIG)).unwrap(), source);
}

#[gpui::test]
fn an_output_path_matching_the_input_warns_without_blocking_apply(cx: &mut TestAppContext) {
    let Project {
        mut work,
        _root,
        _support,
    } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    update_field(
        &mut work,
        Field::Outputs,
        "$FileDir$/$FileNameWithoutExtension$.min.scss",
    );
    work.read(|view, _| {
        let settings = model(view);
        assert!(
            settings
                .selected()
                .unwrap()
                .output_matches_input(&settings.root)
        );
        assert!(settings.can_apply());
    });
}

#[gpui::test]
fn repaint_reuses_validation_and_only_revalidates_the_edited_draft(cx: &mut TestAppContext) {
    use std::cell::Cell;

    use crate::state::settings_watchers::DRAFT_VALIDATIONS;

    let Project { mut work, .. } = Project::new(cx, RULES, true, false);
    select_first(&mut work);
    work.click("watcher-rule-1");
    select_first(&mut work);
    DRAFT_VALIDATIONS.with(|count| count.set(0));
    work.update(|_, _, cx| cx.notify());
    work.settle();
    assert_eq!(DRAFT_VALIDATIONS.with(Cell::get), 0, "unchanged repaint");

    update_field(&mut work, Field::Files, "[");
    assert_eq!(DRAFT_VALIDATIONS.with(Cell::get), 1, "one edited draft");
    work.read(|view, _| assert!(model(view).selected_errors()[Field::Files as usize].is_some()));
}
