use super::*;
use crate::{
    refactor_test_support::{Workbench, edit_file, held_script, uri, with_server},
    state::{
        refactor_scenes::RefactorScene,
        scenes::{Step, find},
    },
};
use gpui::TestAppContext;
use serde_json::{Value, json};
use std::fs;
use tempest_text::{EditCommand, EditKind};

fn changes(edits: Vec<Value>) -> Value {
    json!({"documentChanges": edits})
}

fn annotated_changes(edits: Vec<Value>) -> Value {
    let mut edit = changes(edits);
    edit["changeAnnotations"] = json!({
        "review": {"label": "Generated code", "needsConfirmation": true, "description": "Review the generated change"}
    });
    edit
}

fn fixture_project(cx: &mut TestAppContext) -> (tempfile::TempDir, Workbench) {
    let temp = tempfile::tempdir().unwrap();
    let work = Workbench::new(temp.path(), cx);
    (temp, work)
}

fn assert_disk(files: &[(&Path, &[u8])]) {
    for (path, expected) in files {
        assert_eq!(fs::read(path).unwrap(), *expected, "{}", path.display());
    }
}

fn buttons(work: &Workbench, expected: &[&str]) {
    work.read(|view, _| {
        let dialog = view.dialog.as_ref().expect("expected choice dialog");
        assert_eq!(
            dialog
                .buttons
                .iter()
                .map(|button| button.title)
                .collect::<Vec<_>>(),
            expected
        );
    });
}

fn wait_for_preview(work: &mut Workbench) {
    work.until("refactor preview did not open", |work| {
        work.read(|view, _| {
            view.dock.visible_on(crate::state::dock::Side::Bottom)
                && view.refactor.preview.is_some()
        })
    });
}

#[gpui::test]
fn pushed_edit_undo_and_redo_restore_all_three_disk_files(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let open = work.write("open.ts", b"old\n");
        let first = work.write("first.ts", b"old\r\nnext\r\n");
        let second = work.write("second.ts", b"old\n");
        let id = work.open(&open);
        let edit = changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&first, 3, "new", None),
            edit_file(&second, 3, "new", None),
        ]);
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
        work.command();
        wait_for_preview(work);
        assert!(!fixture.messages().iter().any(|msg| msg["id"] == "apply"));
        work.keys("cmd-enter");
        assert_eq!(work.apply_response(fixture), json!({"applied": true}));
        work.until("the apply command did not finish", |work| {
            work.read(|view, _| view.refactor.pending_action.is_none())
        });
        let before = [
            (&open as &Path, b"old\n" as &[u8]),
            (&first, b"old\r\nnext\r\n"),
            (&second, b"old\n"),
        ];
        let after = [
            (&open as &Path, b"new\n" as &[u8]),
            (&first, b"new\r\nnext\r\n"),
            (&second, b"new\n"),
        ];
        assert_disk(&after);
        assert_eq!(work.text(id), "new\n");
        assert_eq!(work.read(|view, _| view.documents.tabs.len()), 1);
        work.keys("cmd-z");
        assert_eq!(work.text(id), "old\n");
        assert_disk(&before);
        work.keys("shift-cmd-z");
        assert_eq!(work.text(id), "new\n");
        assert_disk(&after);
        work.until("didChange and didSave did not reach the server", |_| {
            fixture
                .messages()
                .iter()
                .filter(|msg| msg["method"] == "textDocument/didSave")
                .count()
                >= 3
        });
        let frames = fixture.messages();
        let reply = frames.iter().position(|msg| msg["id"] == "apply").unwrap();
        let changed = frames
            .iter()
            .position(|msg| msg["method"] == "textDocument/didChange")
            .unwrap();
        assert!(changed < reply);
    });
}

#[gpui::test]
fn unrelated_document_keeps_its_own_undo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let touched = work.write("touched.ts", "old");
    let unrelated = work.write("unrelated.ts", "other");
    let id = work.open(&touched);
    work.apply(
        work.plan(changes(vec![edit_file(&touched, 3, "new", None)])),
        "Rename",
    );
    let other_id = work.open(&unrelated);
    work.update(|view, _, cx| view.edit(EditCommand::Insert("local "), EditKind::Isolated, cx));
    work.keys("cmd-z");
    assert_eq!(work.text(other_id), "other");
    assert_eq!(work.text(id), "new");
    assert_disk(&[(&touched, b"new"), (&unrelated, b"other")]);
}

#[gpui::test]
fn an_older_workspace_entry_blocks_local_undo_until_the_newer_entry_is_undone(
    cx: &mut TestAppContext,
) {
    let (_temp, mut work) = fixture_project(cx);
    let a = work.write("a.ts", "old");
    let b = work.write("b.ts", "old");
    let c = work.write("c.ts", "old");
    work.open(&a);
    work.open(&b);
    work.apply(
        work.plan(changes(vec![
            edit_file(&a, 3, "new", None),
            edit_file(&b, 3, "new", None),
        ])),
        "Rename A",
    );
    work.open(&c);
    work.apply(
        work.plan(changes(vec![edit_file(&c, 3, "new", None)])),
        "Rename B",
    );
    let id = work.open(&a);
    work.keys("cmd-z");
    assert_eq!(work.text(id), "new");
    assert_disk(&[(&a, b"new"), (&b, b"new"), (&c, b"new")]);
    work.read(|view, _| {
        let dialog = view
            .dialog
            .as_ref()
            .expect("expected workspace undo notice");
        assert!(dialog.title.contains("Undo 'Rename B' first"));
    });
}

#[gpui::test]
fn disk_only_workspace_history_yields_to_local_undo_and_redo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let disk = work.write("disk.ts", "old");
    let local = work.write("local.ts", "other");
    work.apply(
        work.plan(changes(vec![edit_file(&disk, 3, "new", None)])),
        "Rename",
    );
    let id = work.open(&local);
    work.update(|view, _, cx| view.edit(EditCommand::Insert("local "), EditKind::Isolated, cx));
    work.keys("cmd-z");
    assert_eq!(work.text(id), "other");
    work.keys("shift-cmd-z");
    assert_eq!(work.text(id), "local other");
    assert_disk(&[(&disk, b"new"), (&local, b"other")]);
}

#[gpui::test]
fn refactor_auto_saves_clean_members_and_preserves_unsaved_dirty_members(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let clean = work.write("clean.ts", "old");
    let dirty = work.write("dirty.ts", "tail");
    let clean_id = work.open(&clean);
    let dirty_id = work.open(&dirty);
    work.update(|view, _, cx| view.edit(EditCommand::Insert("old "), EditKind::Isolated, cx));
    let edit = changes(vec![
        edit_file(&clean, 3, "new", None),
        edit_file(&dirty, 3, "new", None),
    ]);
    work.apply(work.plan(edit), "Rename");
    assert_eq!(work.text(clean_id), "new");
    assert_eq!(work.text(dirty_id), "new tail");
    assert_disk(&[(&clean, b"new"), (&dirty, b"tail")]);
    work.read(|view, _| {
        assert!(!view.documents.get(clean_id).unwrap().dirty);
        assert!(view.documents.get(dirty_id).unwrap().dirty);
    });
}

#[gpui::test]
fn autosave_skips_editorconfig_and_manual_save_creates_its_own_undo_step(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    work.write(
        ".editorconfig",
        "root = true\n[*]\ntrim_trailing_whitespace = true\n",
    );
    let open = work.write("open.ts", "old  \n");
    let disk = work.write("disk.ts", "old  \n");
    let id = work.open(&open);
    work.apply(
        work.plan(changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&disk, 3, "new", None),
        ])),
        "Rename",
    );
    assert_disk(&[(&open, b"new  \n"), (&disk, b"new  \n")]);
    work.keys("cmd-z");
    assert_disk(&[(&open, b"old  \n"), (&disk, b"old  \n")]);
    work.keys("shift-cmd-z");
    assert_disk(&[(&open, b"new  \n"), (&disk, b"new  \n")]);
    work.keys("cmd-s");
    assert_disk(&[(&open, b"new\n"), (&disk, b"new  \n")]);
    work.keys("cmd-z");
    assert_eq!(work.text(id), "new  \n");
    assert_disk(&[(&disk, b"new  \n")]);
    work.keys("cmd-z");
    assert_eq!(work.text(id), "old  \n");
    assert_disk(&[(&disk, b"old  \n")]);
}

#[gpui::test]
fn cancel_and_annotation_exclusion_leave_unchecked_members_untouched(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let open = work.write("open.ts", "old");
        let conflicted = work.write("generated.ts", "old");
        let id = work.open(&open);
        let request = annotated_changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&conflicted, 3, "new", Some("review")),
        ]);
        fs::write(
            fixture.log.with_extension("jsonl.edit"),
            request.to_string(),
        )
        .unwrap();
        work.command();
        wait_for_preview(work);
        assert!(!fixture.messages().iter().any(|msg| msg["id"] == "apply"));
        work.click("refactor-preview-cancel");
        assert_eq!(
            work.apply_response(fixture),
            json!({"applied": false, "failureReason": "cancelled"})
        );
        assert_disk(&[(&open, b"old"), (&conflicted, b"old")]);
        work.until("cancelled command did not finish", |work| {
            work.read(|view, _| view.refactor.pending_action.is_none())
        });

        let plan = work.plan(request);
        work.apply(plan, "Rename");
        wait_for_preview(work);
        work.click("refactor-preview-check-3");
        work.keys("cmd-enter");
        work.until("refactoring did not finish", |work| {
            work.read(|view, _| view.refactor.preview.is_none() && !view.file_operation)
        });
        assert_eq!(work.text(id), "new");
        assert_disk(&[(&open, b"new"), (&conflicted, b"old")]);
    });
}

#[gpui::test]
fn pushed_edit_refuses_disk_change_after_resolution(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let open = work.write("open.ts", "old");
        let annotated = work.write("annotated.ts", "old");
        let disk = work.write("disk.ts", b"old\r\nnext\r\n");
        let id = work.open(&open);
        let edit = annotated_changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&annotated, 3, "new", Some("review")),
            edit_file(&disk, 3, "new", None),
        ]);
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
        work.command();
        wait_for_preview(work);
        let prior_mtime = fs::metadata(&disk).unwrap().modified().unwrap();
        let external = b"old\r\nnext \n";
        fs::write(&disk, external).unwrap();
        fs::File::options()
            .write(true)
            .open(&disk)
            .unwrap()
            .set_modified(prior_mtime)
            .unwrap();
        assert_eq!(
            fs::metadata(&disk).unwrap().modified().unwrap(),
            prior_mtime
        );
        work.keys("cmd-enter");
        work.until("stale preview did not report the changed file", |work| {
            work.read(|view, _| {
                view.refactor
                    .preview
                    .as_ref()
                    .and_then(|panel| panel.stale_reason())
                    .is_some_and(|reason| reason.contains("disk.ts"))
            })
        });
        work.click("refactor-preview-refresh");
        work.until("refresh did not block the stale held request", |work| {
            work.read(|view, _| {
                view.refactor
                    .preview
                    .as_ref()
                    .is_some_and(|panel| panel.refresh_blocked() && !panel.can_apply())
            })
        });
        assert!(work.bounds("refactor-preview-refresh").is_none());
        assert!(!fixture.messages().iter().any(|msg| msg["id"] == "apply"));
        work.click("refactor-preview-cancel");
        let response = work.apply_response(fixture);
        assert_eq!(response["applied"], false);
        assert_eq!(response["failureReason"], "cancelled");
        assert_eq!(work.text(id), "old");
        assert_disk(&[(&open, b"old"), (&annotated, b"old"), (&disk, external)]);
    });
}

#[gpui::test]
fn held_preview_rejects_a_restarted_session_even_at_the_same_generation(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let open = work.write("open.ts", "old");
        let annotated = work.write("annotated.ts", "old");
        let id = work.open(&open);
        let edit = annotated_changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&annotated, 3, "new", Some("review")),
        ]);
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
        work.command();
        wait_for_preview(work);
        // A new session can reuse generation 1. Keep the old transport alive to
        // observe the refusal that would otherwise be dropped during shutdown.
        work.update(|view, _, cx| {
            view.lsp_epoch += 1;
            view.sync_language_server(cx);
        });
        assert!(work.read(|view, _| view.refactor.preview.is_none()));
        assert_eq!(
            work.apply_response(fixture),
            json!({
                "applied": false, "failureReason": "cancelled"
            })
        );
        assert_eq!(work.text(id), "old");
        assert_disk(&[(&open, b"old"), (&annotated, b"old")]);
    });
}

#[gpui::test]
fn unsolicited_push_answers_false_and_writes_nothing(cx: &mut TestAppContext) {
    let script = r#"
    if method == 'textDocument/didOpen':
        uri = message['params']['textDocument']['uri']
        span = dict(start=dict(line=0, character=0), end=dict(line=0, character=3))
        send(dict(id='apply', method='workspace/applyEdit',
                  params=dict(edit=dict(changes={uri: [dict(range=span, newText='new')]}))))
"#;
    with_server(cx, script, |work, fixture| {
        let path = work.write("open.ts", "old");
        let id = work.open(&path);
        assert_eq!(
            work.apply_response(fixture),
            json!({
                "applied": false, "failureReason": "No current refactoring command is awaiting edits"
            })
        );
        assert_eq!(work.text(id), "old");
        assert_disk(&[(&path, b"old")]);
    });
}

#[gpui::test]
fn blocking_conflict_reports_reason_without_applying_other_files(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let open = work.write("open.ts", "old");
    let mixed = work.write("mixed.ts", b"old\r\nline\n");
    let id = work.open(&open);
    work.apply(
        work.plan(changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&mixed, 3, "new", None),
        ])),
        "Rename",
    );
    buttons(&work, &["OK"]);
    work.read(|view, _| {
        assert!(
            view.dialog
                .as_ref()
                .unwrap()
                .body
                .contains("consistent line endings")
        )
    });
    assert_eq!(work.text(id), "old");
    assert_disk(&[(&open, b"old"), (&mixed, b"old\r\nline\n")]);
}

#[gpui::test]
fn participating_tab_stays_isolated_between_disk_write_and_autosave(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let open = work.write("open.ts", "old");
    let disk = work.write("disk.ts", "old");
    let id = work.open(&open);
    let plan = work.plan(changes(vec![
        edit_file(&open, 3, "new", None),
        edit_file(&disk, 3, "new", None),
    ]));
    work.update(|view, _, _| {
        view.refactor.after_disk_write = Some(|view, cx| {
            view.edit(EditCommand::Insert("local"), EditKind::Typing, cx);
        });
    });
    work.apply(plan, "Rename");
    assert_eq!(work.text(id), "new");
    assert_disk(&[(&open, b"new"), (&disk, b"new")]);
}

fn find_replace_during_refactor(cx: &mut TestAppContext, all: bool) {
    let (_temp, mut work) = fixture_project(cx);
    let open = work.write("open.ts", "old");
    let disk = work.write("disk.ts", "old");
    let id = work.open(&open);
    work.keys("alt-cmd-f tab");
    work.visual.simulate_input("replacement");
    work.settle();
    let plan = work.plan(changes(vec![
        edit_file(&open, 3, "old old", None),
        edit_file(&disk, 3, "new", None),
    ]));
    work.update(|view, _, cx| {
        view.start_refactor(plan, Origin::new("Rename"), cx);
        assert!(view.refactor_document_busy(id));
    });
    if all {
        work.visual.dispatch_action(crate::actions::ReplaceAll);
    } else {
        work.visual.dispatch_action(crate::actions::ReplaceOne);
    }
    work.until("refactor did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert_eq!(work.text(id), "old old");
    assert_disk(&[(&open, b"old old"), (&disk, b"new")]);
    work.keys("escape cmd-z");
    assert_eq!(work.text(id), "old");
    assert_disk(&[(&open, b"old"), (&disk, b"old")]);
}

#[gpui::test]
fn find_replace_one_respects_the_refactor_reservation(cx: &mut TestAppContext) {
    find_replace_during_refactor(cx, false);
}

#[gpui::test]
fn find_replace_all_respects_the_refactor_reservation(cx: &mut TestAppContext) {
    find_replace_during_refactor(cx, true);
}

#[gpui::test]
fn failed_apply_keeps_the_previous_workspace_undo_available(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let open = work.write("open.ts", "before");
    let disk = work.write("disk.ts", "before");
    let id = work.open(&open);
    work.apply(
        work.plan(changes(vec![
            edit_file(&open, 6, "first", None),
            edit_file(&disk, 6, "first", None),
        ])),
        "First",
    );
    let create = work.root.join("occupied.ts");
    let plan = work.plan(changes(vec![
        edit_file(&open, 5, "second", None),
        edit_file(&disk, 5, "second", None),
        json!({"kind": "create", "uri": uri(&create)}),
    ]));
    work.update(|view, _, _| {
        view.refactor.after_disk_write = Some(|view, _| {
            let path = view
                .documents
                .active()
                .unwrap()
                .path
                .with_file_name("occupied.ts");
            fs::write(path, "independent").unwrap();
        });
    });
    work.apply(plan, "Second");
    buttons(&work, &["OK"]);
    assert_eq!(work.text(id), "first");
    assert_disk(&[
        (&open, b"first"),
        (&disk, b"first"),
        (&create, b"independent"),
    ]);
    work.keys("enter cmd-z");
    assert_eq!(work.text(id), "before");
    assert_disk(&[
        (&open, b"before"),
        (&disk, b"before"),
        (&create, b"independent"),
    ]);
}

#[gpui::test]
fn failed_later_disk_write_rolls_back_an_earlier_disk_write(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let open = work.write("open.ts", "old");
    let edited = work.write("edited.ts", "old");
    let earlier = work.write("earlier.ts", b"old\r\n");
    let later = work.write("later.ts", "old");
    let id = work.open(&open);
    let edited_id = work.open(&edited);
    let plan = work.plan(changes(vec![
        edit_file(&open, 3, "new", None),
        edit_file(&edited, 3, "new", None),
        edit_file(&earlier, 3, "new", None),
        edit_file(&later, 3, "new", None),
    ]));
    let earlier_original = fs::File::open(&earlier).unwrap();
    let permissions = fs::metadata(&later).unwrap().permissions();
    work.update(|view, _, cx| {
        view.start_refactor(plan, Origin::new("Rename"), cx);
        assert!(view.file_operation);
        view.edit(EditCommand::Insert("local"), EditKind::Isolated, cx);
        let mut readonly = permissions.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&later, readonly).unwrap();
    });
    work.until("rollback did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    fs::set_permissions(&later, permissions).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_ne!(
        fs::metadata(&earlier).unwrap().ino(),
        earlier_original.metadata().unwrap().ino(),
        "earlier file was never written"
    );
    assert_disk(&[
        (&open, b"old"),
        (&edited, b"old"),
        (&earlier, b"old\r\n"),
        (&later, b"old"),
    ]);
    assert_eq!(work.text(id), "old");
    assert_eq!(work.text(edited_id), "old");
    work.read(|view, _| {
        let body = &view.dialog.as_ref().unwrap().body;
        assert!(body.contains("later.ts"));
        assert!(!body.contains("edited.ts"));
        assert!(view.workspace_history.newest(Direction::Undo).is_none());
    });
}

#[gpui::test]
fn undo_others_preserves_newer_buffer_edits_and_cancel_preserves_everything(
    cx: &mut TestAppContext,
) {
    let (_temp, mut work) = fixture_project(cx);
    let first = work.write("first.ts", "old");
    let second = work.write("second.ts", "old");
    let disk = work.write("disk.ts", "old");
    let first_id = work.open(&first);
    let second_id = work.open(&second);
    work.apply(
        work.plan(changes(vec![
            edit_file(&first, 3, "new", None),
            edit_file(&second, 3, "new", None),
            edit_file(&disk, 3, "new", None),
        ])),
        "Rename",
    );
    work.update(|view, _, cx| {
        view.edit(EditCommand::Insert("local"), EditKind::Isolated, cx);
        view.documents.switch(first_id);
    });
    work.keys("cmd-z");
    buttons(&work, &["Cancel", "Undo Others"]);
    work.keys("escape");
    assert_disk(&[(&first, b"new"), (&second, b"new"), (&disk, b"new")]);
    assert_eq!(work.text(second_id), "newlocal");
    work.keys("cmd-z");
    work.keys("tab enter");
    assert_eq!(work.text(first_id), "old");
    assert_eq!(work.text(second_id), "newlocal");
    assert_disk(&[(&first, b"old"), (&second, b"new"), (&disk, b"old")]);
}

#[gpui::test]
fn undo_external_save_conflict_never_overwrites_disk(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let first = work.write("first.ts", "old");
    let second = work.write("second.ts", "old");
    let disk = work.write("disk.ts", "old");
    work.open(&first);
    let id = work.open(&second);
    work.apply(
        work.plan(changes(vec![
            edit_file(&first, 3, "new", None),
            edit_file(&second, 3, "new", None),
            edit_file(&disk, 3, "new", None),
        ])),
        "Rename",
    );
    fs::write(&first, "changed externally").unwrap();
    work.keys("cmd-z");
    buttons(&work, &["Cancel", "Undo Others"]);
    work.keys("tab enter");
    assert_eq!(work.text(id), "old");
    assert_disk(&[
        (&first, b"changed externally"),
        (&second, b"old"),
        (&disk, b"old"),
    ]);
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn auto_saved_file_renames_with_same_document_id_and_create_undo_uses_trash(
    cx: &mut TestAppContext,
) {
    let (temp, mut work) = fixture_project(cx);
    let old = work.write("old.ts", "old");
    let directory = work.root.join("sub");
    fs::create_dir(&directory).unwrap();
    let new = directory.join("new.ts");
    let name = format!(
        "tempest-refactor-{}.ts",
        temp.path().file_name().unwrap().to_string_lossy()
    );
    let created = work.root.join(&name);
    let id = work.open(&old);
    let plan = work.plan(changes(vec![
        edit_file(&old, 3, "new", None),
        json!({"kind": "rename", "oldUri": uri(&old), "newUri": uri(&new)}),
        json!({"kind": "create", "uri": uri(&created)}),
        edit_file(&created, 0, "created", None),
    ]));
    work.apply(plan, "Rename and Create");
    assert!(!old.exists());
    assert_disk(&[(&new, b"new"), (&created, b"created")]);
    work.read(|view, _| {
        let doc = view.documents.get(id).unwrap();
        assert_eq!(doc.path, new);
        assert!(!doc.dirty);
    });
    work.keys("cmd-z");
    assert!(!new.exists());
    assert!(!created.exists());
    let trashed = std::env::home_dir().unwrap().join(".Trash").join(name);
    assert_disk(&[(&old, b"old"), (&trashed, b"created")]);
    fs::remove_file(trashed).unwrap();
    assert_eq!(
        work.read(|view, _| view.documents.get(id).unwrap().path.clone()),
        old
    );
    work.keys("shift-cmd-z");
    assert_eq!(
        work.read(|view, _| view.documents.get(id).unwrap().path.clone()),
        new
    );
    assert_disk(&[(&new, b"new"), (&created, b"created")]);
}

#[gpui::test]
fn tree_focus_and_disk_only_history_offer_workspace_undo_and_redo(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let path = work.write("util.ts", "old");
    let new = work.root.join("renamed.ts");
    let import = work.write("import.ts", "old");
    let plan = work.plan(changes(vec![
        edit_file(&import, 3, "new", None),
        json!({"kind": "rename", "oldUri": uri(&path), "newUri": uri(&new)}),
    ]));
    work.apply(plan, "Rename 'util.ts'");
    work.update(|view, window, cx| view.focus_region(FocusRegion::Tree, window, cx));
    work.keys("cmd-z");
    buttons(&work, &["Cancel", "Undo"]);
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "Undo Rename 'util.ts' (2 files)?"
        )
    });
    assert!(new.exists());
    work.keys("tab enter");
    assert!(!new.exists());
    assert_disk(&[(&path, b"old"), (&import, b"old")]);
    work.update(|view, window, cx| view.focus_editor(window, cx));
    work.keys("shift-cmd-z");
    buttons(&work, &["Cancel", "Redo"]);
    work.keys("tab enter");
    assert!(!path.exists());
    assert_disk(&[(&new, b"old"), (&import, b"new")]);

    let id = work.open(&import);
    work.apply(
        work.plan(changes(vec![edit_file(&import, 3, "latest", None)])),
        "Rename in open file",
    );
    work.update(|view, window, cx| view.focus_region(FocusRegion::Tree, window, cx));
    work.keys("cmd-z");
    buttons(&work, &["Cancel", "Undo"]);
    assert_eq!(work.text(id), "latest");
    work.keys("tab enter");
    assert_eq!(work.text(id), "new");
}

#[gpui::test]
fn file_operation_gate_refuses_second_refactor_and_tree_operation(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let a = work.write("a.ts", "old");
    let b = work.write("b.ts", "old");
    let first = work.plan(changes(vec![edit_file(&a, 3, "new", None)]));
    let second = work.plan(changes(vec![edit_file(&b, 3, "new", None)]));
    work.update(|view, window, cx| {
        view.start_refactor(first, Origin::new("First"), cx);
        assert!(view.file_operation);
        view.start_refactor(second, Origin::new("Second"), cx);
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "File operation in progress"
        );
        view.respond_dialog(Choice::Ok, cx);
        view.run_refactor_gated_tree_action(ActionId::NewFile, window, cx);
    });
    work.until("first refactor did not finish", |work| {
        !work.read(|view, _| view.file_operation)
    });
    assert_disk(&[(&a, b"new"), (&b, b"old")]);
    work.read(|view, _| {
        assert_eq!(
            view.dialog.as_ref().unwrap().title,
            "File operation in progress"
        );
        assert_eq!(
            view.workspace_history
                .newest(Direction::Undo)
                .unwrap()
                .label,
            "First"
        );
    });
}

#[gpui::test]
fn undo_cancels_the_editor_mark_before_replaying_workspace_history(cx: &mut TestAppContext) {
    let (_temp, mut work) = fixture_project(cx);
    let open = work.write("open.ts", "old");
    let disk = work.write("disk.ts", "old");
    let id = work.open(&open);
    work.apply(
        work.plan(changes(vec![
            edit_file(&open, 3, "new", None),
            edit_file(&disk, 3, "new", None),
        ])),
        "Rename",
    );
    work.mark("tiếng");
    work.keys("cmd-z");
    assert_eq!(work.text(id), "new");
    assert_disk(&[(&disk, b"new")]);
    work.keys("cmd-z");
    assert_eq!(work.text(id), "old");
    assert_disk(&[(&disk, b"old")]);
}

#[test]
fn conflict_preview_is_registered_without_a_separate_modal_scene() {
    assert!(find("refactor-conflicts").is_err());
    assert!(find("refactor-preview-conflicts").is_ok_and(|scene| {
        scene.steps
            == [
                Step::ShowShell,
                Step::MainTree,
                Step::Refactor(RefactorScene::PreviewConflicts),
            ]
    }));
}

#[gpui::test]
fn undo_conflict_scene_renders_its_dialog_in_both_squall_themes(cx: &mut TestAppContext) {
    use crate::{state::theme::Appearance, theme_adapter::ThemeAdapter};

    let kind = RefactorScene::UndoConflict;
    assert!(
        find("refactor-undo-conflict")
            .is_ok_and(|scene| scene.steps == [Step::ShowShell, Step::Refactor(kind)])
    );
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/ts-sample");
    let title = "Could not Undo all refactoring changes";
    for appearance in [Appearance::Dark, Appearance::Light] {
        let mut work = Workbench::new(&root, cx);
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        work.update(|view, window, cx| view.arrange_refactor_scene(kind, window, cx));
        work.until(title, |work| {
            work.read(|view, _| view.refactor_scene_ready(kind))
        });
        assert_eq!(
            work.read(|view, _| view.dialog.as_ref().unwrap().title.clone()),
            title
        );
        buttons(&work, &["Cancel", "Undo Others"]);
        assert!(work.bounds("modal-panel").is_some(), "{title}");
        assert!(work.bounds("dialog-body").is_some(), "{title}");
    }
}

#[gpui::test]
fn closing_an_open_preview_member_refuses_the_held_edit(cx: &mut TestAppContext) {
    with_server(cx, held_script(), |work, fixture| {
        let sibling = work.write("sibling.ts", "old");
        let origin = work.write("origin.ts", "old");
        let member_id = work.open(&sibling);
        let origin_id = work.open(&origin);
        let edit = changes(vec![edit_file(&sibling, 3, "new", None)]);
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
        work.command();
        wait_for_preview(work);
        work.update(|view, _, cx| view.close_document(member_id, cx));
        let result = work.apply_response(fixture);
        assert_eq!(result["applied"], false);
        assert!(work.read(
            |view, _| view.refactor.preview.is_none() && view.refactor.pending_action.is_none()
        ));
        assert_eq!(work.text(origin_id), "old");
        assert_disk(&[(&origin, b"old"), (&sibling, b"old")]);
    });
}

fn closing_resource_member(cx: &mut TestAppContext, directory: bool) {
    with_server(cx, held_script(), |work, fixture| {
        let old = work.root.join(if directory { "folder" } else { "old.ts" });
        let new = work.root.join(if directory { "renamed" } else { "new.ts" });
        let member = if directory {
            fs::create_dir(&old).unwrap();
            old.join("member.ts")
        } else {
            old.clone()
        };
        fs::write(&member, "old").unwrap();
        let origin = work.write("origin.ts", "origin");
        let member_id = work.open(&member);
        work.open(&origin);
        let edit = changes(vec![
            json!({"kind":"rename","oldUri":uri(&old),"newUri":uri(&new)}),
        ]);
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
        work.command();
        wait_for_preview(work);
        work.update(|view, _, cx| view.close_document(member_id, cx));
        assert!(
            work.read(|view, _| view.refactor.preview.is_none()),
            "rename preview survived closing {}",
            member.display()
        );
        assert_eq!(work.apply_response(fixture)["applied"], false);
        assert_eq!(fs::read_to_string(member).unwrap(), "old");
        assert!(!new.exists());
    });
}

#[gpui::test]
fn closing_a_renamed_file_refuses_the_held_edit(cx: &mut TestAppContext) {
    closing_resource_member(cx, false);
}

#[gpui::test]
fn closing_a_descendant_of_a_renamed_folder_refuses_the_held_edit(cx: &mut TestAppContext) {
    closing_resource_member(cx, true);
}

#[gpui::test]
fn late_edit_from_a_cancelled_command_cannot_own_the_next_preview(cx: &mut TestAppContext) {
    const SCRIPT: &str = r#"
    if method == 'workspace/executeCommand':
        def push(edit_id, label):
            with open(log + '.edit') as edit:
                send(dict(id=edit_id, method='workspace/applyEdit',
                          params=dict(label=label, edit=json.load(edit))))
        if 'first_execute' not in globals():
            first_execute = message['id']
            push('apply', 'First command')
        else:
            second_execute = message['id']
            if 'first_drained' in globals():
                push('next', 'Second command')
    if message.get('id') == 'apply' and method is None:
        import threading
        threading.Timer(1, lambda: push('late', 'Cancelled command')).start()
    if message.get('id') == 'late' and method is None:
        send(dict(id=first_execute, result=None))
        first_drained = True
        if 'second_execute' in globals():
            push('next', 'Second command')
    if message.get('id') == 'next' and method is None:
        send(dict(id=second_execute, result=None))
"#;
    with_server(cx, SCRIPT, |work, fixture| {
        let path = work.write("origin.ts", "old");
        let id = work.open(&path);
        let edit = changes(vec![edit_file(&path, 3, "new", None)]);
        fs::write(fixture.log.with_extension("jsonl.edit"), edit.to_string()).unwrap();
        work.command();
        wait_for_preview(work);
        work.update(|view, window, cx| {
            view.hide_dock_side(crate::state::dock::Side::Bottom, window, cx)
        });
        assert_eq!(work.apply_response(fixture)["applied"], false);
        work.command();
        wait_for_preview(work);
        let title = work.read(|view, _| {
            view.refactor
                .preview
                .as_ref()
                .unwrap()
                .origin
                .as_ref()
                .unwrap()
                .label
                .clone()
        });
        assert_eq!(title, "Second command");
        let late = fixture
            .messages()
            .into_iter()
            .find(|frame| frame["id"] == "late")
            .unwrap();
        assert_eq!(late["result"]["applied"], false);
        assert_eq!(work.text(id), "old");
    });
}
