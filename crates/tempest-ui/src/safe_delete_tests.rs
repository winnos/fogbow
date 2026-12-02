use std::fs;

use gpui::TestAppContext;
use serde_json::json;

use crate::{
    refactor_test_support::{Workbench, with_server_capabilities},
    state::{
        dialog::{Choice, Dialog, Kind},
        find_results::{Source, Status},
    },
};

const DECLARATION: &str = "function retired() {}\n";
const USED: &str =
    "function retired() {}\nretired();\n// retired once\nconst caption = 'retired';\n";
const REFERENCES: &str = r#"
    if method == 'textDocument/references':
        with open(log + '.safe-delete') as refs:
            send(dict(id=message['id'], result=json.load(refs)))
"#;

fn run_symbol_test(
    cx: &mut TestAppContext,
    source: &str,
    lines: &[usize],
    test: impl FnOnce(&mut Workbench, u64),
) {
    with_server_capabilities(
        cx,
        REFERENCES,
        "referencesProvider=True, codeActionProvider=True",
        |work, fixture| {
            let path = work.write("retirement.ts", source);
            let id = work.open(&path);
            let refs: Vec<_> = lines
                .iter()
                .map(|&line| {
                    let character = if line == 0 { 9 } else { 0 };
                    json!({
                        "uri": crate::refactor_test_support::uri(&path),
                        "range": {
                            "start": {"line": line, "character": character},
                            "end": {"line": line, "character": character + "retired".len()},
                        }
                    })
                })
                .collect();
            fs::write(
                fixture.log.with_extension("jsonl.safe-delete"),
                json!(refs).to_string(),
            )
            .unwrap();
            work.until(
                "references server did not acknowledge the document",
                |work| {
                    work.read(|view, _| {
                        view.language_server_ready()
                            && view.lsp_attached.contains_key(&id)
                            && view
                                .lsp_versions
                                .values()
                                .any(|&(local, _)| local == view.documents.get(id).unwrap().version)
                    })
                },
            );
            work.update(|view, _, cx| view.select_at(9, false, false, cx));
            work.keys("cmd-delete");
            test(work, id);
        },
    );
}

#[gpui::test]
fn removes_an_unused_symbol_in_one_editor_undo(cx: &mut TestAppContext) {
    run_symbol_test(cx, DECLARATION, &[0], |work, id| {
        work.until("unused declaration was not deleted", |work| {
            work.text(id).is_empty()
        });
        work.read(|view, _| assert!(view.dialog.is_none()));
        work.keys("cmd-z");
        assert_eq!(work.text(id), DECLARATION);
    });
}

#[gpui::test]
fn symbol_in_an_inferred_javascript_project_requires_confirmation(cx: &mut TestAppContext) {
    let inferred_references = r#"
    if method == 'textDocument/references':
        send(dict(id=message['id'], result=[]))
"#;
    let source = "export function format() {}\n";
    with_server_capabilities(
        cx,
        inferred_references,
        "referencesProvider=True",
        |work, _| {
            let path = work.write("util.js", source);
            work.write("view.js", "import { format } from './util.js'; format();");
            let id = work.open(&path);
            work.until("the server did not attach the declaration", |work| {
                work.read(|view, _| {
                    view.language_server_ready() && view.lsp_attached.contains_key(&id)
                })
            });
            work.update(|view, _, cx| {
                view.select_at(source.find("format").unwrap(), false, false, cx)
            });
            work.keys("cmd-delete");
            work.until("Safe Delete did not finish", |work| {
                work.text(id) != source || work.read(|view, _| view.dialog.is_some())
            });
            assert_eq!(work.text(id), source);
            work.read(|view, _| {
                let dialog = view.dialog.as_ref().unwrap();
                assert!(matches!(dialog.kind, Kind::SafeDelete { .. }));
                assert!(
                    dialog
                        .body
                        .contains("TypeScript does not see the whole project")
                );
            });
        },
    );
}

#[gpui::test]
fn symbol_editing_an_open_caller_during_the_check_requires_confirmation(cx: &mut TestAppContext) {
    use std::time::Duration;
    use tempest_text::{Change, EditKind, SelectionSet, Transaction};

    let paused_references = r#"
    if method == 'textDocument/references':
        import os, time
        open(log + '.checking', 'w').close()
        for _ in range(500):
            if os.path.exists(log + '.release'):
                break
            time.sleep(0.01)
        send(dict(id=message['id'], result=[]))
"#;
    with_server_capabilities(
        cx,
        paused_references,
        "referencesProvider=True",
        |work, fixture| {
            let caller_path = work.write("caller.ts", "");
            let caller = work.open(&caller_path);
            let path = work.write("retirement.ts", DECLARATION);
            let id = work.open(&path);
            work.until("the server did not attach the declaration", |work| {
                work.read(|view, _| {
                    view.language_server_ready() && view.lsp_attached.contains_key(&id)
                })
            });
            work.update(|view, _, cx| view.select_at(9, false, false, cx));
            work.keys("cmd-delete");
            let checking = fixture.log.with_extension("jsonl.checking");
            work.until("the references query did not start", |_| checking.exists());
            work.update(|view, _, _| {
                let doc = view.documents.get_mut(caller).unwrap();
                let text = "retired();\n";
                let tx = Transaction::new(
                    vec![Change::new(0..0, text)],
                    doc.selections.clone(),
                    SelectionSet::caret(text.len()),
                );
                doc.apply(&tx, EditKind::Isolated, Duration::ZERO).unwrap();
            });
            fs::write(fixture.log.with_extension("jsonl.release"), "").unwrap();
            work.until("Safe Delete did not finish", |work| {
                work.text(id).is_empty() || work.read(|view, _| view.dialog.is_some())
            });
            assert_eq!(work.text(id), DECLARATION);
        },
    );
}

#[gpui::test]
fn detects_usages_and_runs_delete_anyway(cx: &mut TestAppContext) {
    run_symbol_test(cx, USED, &[0, 1], |work, id| {
        wait_for_usage_dialog(work);
        work.read(|view, _| {
            let dialog = view.dialog.as_ref().unwrap();
            assert_eq!(dialog.title, "Usages detected");
            assert_eq!(dialog.body, "1 usage in 1 file.");
            assert_eq!(dialog.buttons[dialog.focused].choice, Choice::Cancel);
        });
        assert_eq!(work.text(id), USED);
        work.keys("tab tab enter");
        work.until("Delete Anyway did not remove the declaration", |work| {
            work.text(id).starts_with("retired();")
        });
        work.keys("cmd-z");
        assert_eq!(work.text(id), USED);
    });
}

#[gpui::test]
fn the_checkbox_adds_text_occurrences_and_view_usages_hands_off_the_same_count(
    cx: &mut TestAppContext,
) {
    run_symbol_test(cx, USED, &[0, 1], |work, id| {
        wait_for_usage_dialog(work);
        work.keys("tab space");
        work.until("text usage search did not finish", |work| {
            work.read(|view, _| {
                view.dialog
                    .as_ref()
                    .is_some_and(|dialog| dialog.body.contains("Text occurrences: 2"))
            })
        });
        work.keys("shift-tab shift-tab");
        work.read(|view, _| {
            let dialog = view.dialog.as_ref().unwrap();
            assert_eq!(dialog.buttons[dialog.focused].choice, Choice::ViewUsages);
        });
        work.keys("enter");
        work.until("View Usages did not populate Find", |work| {
            work.visual
                .executor()
                .advance_clock(std::time::Duration::from_millis(32));
            work.read(|view, _| {
                let Some(tab) = view.find_window.window.active() else {
                    return false;
                };
                matches!(tab.source, Source::Usages(_))
                    && matches!(&tab.run.status, Status::Done(summary) if summary.matches == 3)
            })
        });
        assert_eq!(work.text(id), USED);
    });
}

#[gpui::test]
fn server_not_ready_is_unknown_and_escape_cancels(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = work.write("not-ready.ts", DECLARATION);
    let id = work.open(&path);
    work.update(|view, _, cx| view.select_at(9, false, false, cx));
    work.keys("cmd-delete");
    wait_for_usage_dialog(&mut work);
    work.read(|view, _| {
        let dialog = view.dialog.as_ref().unwrap();
        assert!(
            dialog.body.starts_with("Usages could not be checked:"),
            "{}",
            dialog.body
        );
        assert_eq!(
            dialog
                .buttons
                .iter()
                .map(|button| button.choice)
                .collect::<Vec<_>>(),
            [Choice::DeleteAnyway, Choice::Cancel]
        );
    });
    work.keys("escape");
    work.read(|view, _| assert!(view.dialog.is_none()));
    assert_eq!(work.text(id), DECLARATION);
}

fn wait_for_usage_dialog(work: &mut Workbench) {
    work.until("Safe Delete dialog did not open", |work| {
        work.read(|view, _| {
            view.dialog
                .as_ref()
                .is_some_and(|dialog| matches!(dialog.kind, Kind::SafeDelete { .. }))
        })
    });
}

#[test]
fn dialog_keys_cancel_act_on_focused_button_and_toggle_the_checkbox() {
    let mut dialog = Dialog::usages_detected("a.ts".into(), String::new(), true);
    assert_eq!(dialog.key("escape", false, false), Some(Choice::Cancel));
    assert_eq!(dialog.key("enter", false, false), Some(Choice::Cancel));
    assert_eq!(dialog.key("space", false, false), Some(Choice::Cancel));
    assert_eq!(dialog.key("tab", false, false), None);
    assert_eq!(dialog.focused, dialog.buttons.len());
    assert_eq!(
        dialog.key("enter", false, false),
        Some(Choice::ToggleTextOccurrences)
    );
    assert_eq!(
        dialog.key("space", false, false),
        Some(Choice::ToggleTextOccurrences)
    );
    dialog.key("tab", false, false);
    assert_eq!(
        dialog.key("enter", false, false),
        Some(Choice::DeleteAnyway)
    );
    assert_eq!(
        dialog.key("space", false, false),
        Some(Choice::DeleteAnyway)
    );
    dialog.key("tab", false, false);
    assert_eq!(dialog.key("enter", false, false), Some(Choice::ViewUsages));
    assert_eq!(dialog.key("space", false, false), Some(Choice::ViewUsages));
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn file_editing_an_open_importer_during_the_scan_requires_confirmation(cx: &mut TestAppContext) {
    use crate::state::trust::FolderTrust;
    use gpui::EntityInputHandler;

    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("project");
    fs::create_dir(&root).unwrap();
    let support = temporary.path().join("support");
    tempest_project::TrustStore::load(&support)
        .trust(&root)
        .unwrap();
    let mut work = Workbench::new(&root, cx);
    let path = work.write("report.ts", "export const report = 1;");
    let importer = work.write("caller.ts", "");
    let id = work.open(&importer);
    work.update(|view, window, cx| {
        view.folder_trust = Some(FolderTrust::load(root.clone(), support));
        view.lsp_shutdown_started = true;
        view.open_safe_delete_file(path.clone(), cx);
        view.replace_text_in_range(None, "import './report';\n", window, cx);
    });
    assert_eq!(work.text(id), "import './report';\n");
    work.until("Safe Delete did not finish", |work| {
        !path.exists()
            || work.read(|view, _| {
                view.dialog
                    .as_ref()
                    .is_some_and(|dialog| matches!(dialog.kind, Kind::SafeDelete { .. }))
            })
    });
    assert!(
        path.exists(),
        "the scan used an out-of-date importer buffer"
    );
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn file_replaced_before_the_scan_is_not_trashed(cx: &mut TestAppContext) {
    use crate::state::trust::FolderTrust;

    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("project");
    fs::create_dir(&root).unwrap();
    let support = temporary.path().join("support");
    tempest_project::TrustStore::load(&support)
        .trust(&root)
        .unwrap();
    let mut work = Workbench::new(&root, cx);
    let path = work.write("report.ts", "export const original = 1;");
    let replacement = work.write("replacement.ts", "export const replacement = 1;");
    work.update(|view, _, cx| {
        view.folder_trust = Some(FolderTrust::load(root.clone(), support));
        view.lsp_shutdown_started = true;
        view.open_safe_delete_file(path.clone(), cx);
        fs::rename(replacement, &path).unwrap();
    });
    work.until("Safe Delete did not finish", |work| {
        !path.exists() || work.read(|view, _| view.dialog.is_some())
    });
    assert_eq!(
        fs::read_to_string(&path).expect("the replacement was trashed"),
        "export const replacement = 1;"
    );
    work.read(|view, _| {
        assert!(!matches!(
            view.dialog.as_ref().unwrap().kind,
            Kind::SafeDelete { .. }
        ));
    });
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn file_from_project_tree_lists_importers_and_undo_requires_confirmation(cx: &mut TestAppContext) {
    use crate::state::{focus::FocusRegion, trust::FolderTrust};
    use std::os::unix::fs::symlink;

    let temporary = tempfile::tempdir().unwrap();
    let parent = temporary.path().join("real");
    let alias = temporary.path().join("linked");
    let root = parent.join("project");
    fs::create_dir_all(&root).unwrap();
    symlink(&parent, &alias).unwrap();
    let shown = alias.join("project");
    let support = temporary.path().join("support");
    tempest_project::TrustStore::load(&support)
        .trust(&root)
        .unwrap();
    fs::write(root.join("report.ts"), "export const report = 1;\n").unwrap();
    fs::write(
        root.join("report-user.ts"),
        "export { report } from './report';\n",
    )
    .unwrap();

    let mut work = Workbench::new(&shown, cx);
    let selected = shown.join("report.ts");
    let id = work.open(&selected.canonicalize().unwrap());
    work.until("Project tree did not list the selected file", |work| {
        work.read(|view, cx| {
            view.project
                .as_ref()
                .unwrap()
                .read(cx)
                .state
                .key_for_path(&selected)
                .is_some()
        })
    });
    work.update(|view, window, cx| {
        view.folder_trust = Some(FolderTrust::load(shown.clone(), support));
        view.lsp_shutdown_started = true;
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            let key = tree.state.key_for_path(&selected).unwrap();
            tree.state.select(key);
            cx.notify();
        });
        view.focus_region(FocusRegion::Tree, window, cx);
    });

    work.keys("cmd-delete");
    wait_for_usage_dialog(&mut work);
    work.read(|view, _| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.path.as_deref(), Some("report.ts"));
        assert_eq!(dialog.body, "1 usage in 1 file.");
        assert_eq!(
            dialog
                .buttons
                .iter()
                .map(|button| button.choice)
                .collect::<Vec<_>>(),
            [Choice::DeleteAnyway, Choice::Cancel]
        );
    });
    assert!(work.bounds("safe-delete-importers").is_some());
    assert!(selected.exists());
    work.keys("shift-tab enter");
    work.until("confirmed file deletion did not finish", |work| {
        !selected.exists() && work.read(|view, _| !view.file_operation)
    });
    work.read(|view, _| assert!(view.documents.get(id).is_none()));

    work.keys("cmd-z");
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Undo Safe Delete (1 file)?"
        )
    });
    assert!(!selected.exists());
    work.keys("tab enter");
    work.until("confirmed workspace Undo did not restore the file", |_| {
        selected.exists()
    });
    assert_eq!(
        fs::read_to_string(&selected).unwrap(),
        "export const report = 1;\n"
    );
    work.keys("cmd-shift-z");
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Redo Safe Delete (1 file)?"
        )
    });
    assert!(selected.exists());
    work.keys("tab enter");
    work.until("confirmed workspace Redo did not trash the file", |_| {
        !selected.exists()
    });
    work.keys("cmd-z tab enter");
    work.until("the file was not restored after testing Redo", |_| {
        selected.exists()
    });
}

#[gpui::test]
fn file_unknown_leaves_disk_intact_until_explicit_confirmation(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(root.path(), cx);
    let path = work.write("unknown.ts", "export const value = 1;");
    work.update(|view, _, cx| view.open_safe_delete_file(path.clone(), cx));
    wait_for_usage_dialog(&mut work);
    work.read(|view, _| {
        let dialog = view.dialog.as_ref().unwrap();
        assert!(dialog.body.starts_with("Usages could not be checked:"));
    });
    work.keys("enter");
    assert!(path.exists());
    work.read(|view, _| assert!(view.dialog.is_none()));
}

#[gpui::test]
fn file_dialog_keeps_two_thousand_importers_in_a_bounded_list(cx: &mut TestAppContext) {
    use crate::{
        state::{focus::FocusRegion, trust::FolderTrust},
        theme_adapter::ThemeAdapter,
    };

    const IMPORTERS: usize = 2_000;
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("project");
    fs::create_dir_all(root.join("views")).unwrap();
    let root = root.canonicalize().unwrap();
    let support = temporary.path().join("support");
    tempest_project::TrustStore::load(&support)
        .trust(&root)
        .unwrap();
    let selected = root.join("report.ts");
    fs::write(&selected, "export const report = 1;\n").unwrap();
    for index in 0..IMPORTERS {
        fs::write(
            root.join(format!("views/view-{index}.ts")),
            "export { report } from '../report';\n",
        )
        .unwrap();
    }

    let mut work = Workbench::new(&root, cx);
    work.open(&selected);
    work.until("Project tree did not list the selected file", |work| {
        work.read(|view, cx| {
            view.project
                .as_ref()
                .unwrap()
                .read(cx)
                .state
                .key_for_path(&selected)
                .is_some()
        })
    });
    work.update(|view, window, cx| {
        view.folder_trust = Some(FolderTrust::load(root.clone(), support));
        view.lsp_shutdown_started = true;
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            let key = tree.state.key_for_path(&selected).unwrap();
            tree.state.select(key);
            cx.notify();
        });
        view.focus_region(FocusRegion::Tree, window, cx);
    });

    work.keys("cmd-delete");
    wait_for_usage_dialog(&mut work);
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().body,
            format!("{IMPORTERS} usages in {IMPORTERS} files.")
        );
        let session = view.refactor_gen.safe_delete_file.as_ref().unwrap();
        assert_eq!(session.importers.len(), IMPORTERS);
        assert!(
            session
                .importers
                .iter()
                .all(|row| row.path.starts_with("views") && row.specifier == "../report")
        );
    });
    let list = work.bounds("safe-delete-importers").unwrap();
    let (rows, row_height) = work.read(|_, cx| {
        let scales = &cx.global::<ThemeAdapter>().scales;
        (
            scales.metric.picker_max_rows,
            scales.metric.picker_row_height,
        )
    });
    assert!(rows < IMPORTERS as f32);
    assert!(
        (f32::from(list.size.height) - rows * row_height).abs() < 1.,
        "the importer list grew to {:?}",
        list.size.height
    );
    work.keys("escape");
    assert!(selected.exists());
}
