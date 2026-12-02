use super::*;
use crate::state::documents::{DocumentEdit, Documents};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tempest_lsp::{
    lifecycle::Encoding,
    sync::{Position, Range, key_to_uri},
    workspace_edit::{Annotation, Operation, TextEdit, WorkspaceEdit},
};
use tempest_project::{DocumentKey, open_file};
use tempest_text::{Change, EditKind, SelectionSet, Transaction};
use tempfile::TempDir;

const NOW: Duration = Duration::ZERO;

struct Project {
    _temp: TempDir,
    root: PathBuf,
}
impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        Self { _temp: temp, root }
    }
    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.join(name);
        fs::write(&path, bytes).unwrap();
        path
    }
    fn resolve(&self, operations: Vec<Operation>) -> EditPlan {
        self.resolve_with(operations, Encoding::Utf16, &Sources::default())
            .unwrap()
    }
    fn resolve_with(
        &self,
        operations: Vec<Operation>,
        encoding: Encoding,
        sources: &Sources,
    ) -> Result<EditPlan, PlanError> {
        resolve(
            &WorkspaceEdit {
                operations,
                ..Default::default()
            },
            encoding,
            sources,
            &self.root,
        )
    }
}

fn uri(path: &Path) -> String {
    key_to_uri(&DocumentKey::new(path).unwrap()).unwrap()
}
fn future_uri(path: &Path) -> String {
    format!(
        "{}/{}",
        uri(path.parent().unwrap()),
        path.file_name().unwrap().to_str().unwrap()
    )
}
fn replace(line: usize, start: usize, end: usize, text: &str) -> TextEdit {
    TextEdit {
        range: Range {
            start: Position {
                line,
                character: start,
            },
            end: Position {
                line,
                character: end,
            },
        },
        new_text: text.into(),
        annotation: None,
    }
}
fn edit(path: &Path, edits: Vec<TextEdit>) -> Operation {
    Operation::Edit {
        uri: uri(path),
        version: None,
        edits,
    }
}
fn create(path: &Path) -> Operation {
    Operation::Create {
        uri: future_uri(path),
        overwrite: false,
        ignore_if_exists: false,
    }
}
fn rename(from: &Path, to: &Path) -> Operation {
    Operation::Rename {
        old_uri: uri(from),
        new_uri: future_uri(to),
        overwrite: false,
        ignore_if_exists: false,
    }
}
fn open(documents: &mut Documents, path: &Path) -> u64 {
    let id = documents.request_open(path.to_owned(), None).unwrap().id;
    documents.complete_open(id, Ok(open_file(path).unwrap()));
    id
}
fn open_text(documents: &Documents, id: u64) -> String {
    documents
        .get(id)
        .unwrap()
        .buffer
        .as_ref()
        .unwrap()
        .to_string()
}
fn change_open(documents: &mut Documents, id: u64, text: &str) {
    let doc = documents.get_mut(id).unwrap();
    let len = doc.buffer.as_ref().unwrap().len_bytes();
    let tx = Transaction::new(
        vec![Change::new(0..len, text)],
        doc.selections.clone(),
        SelectionSet::caret(text.len()),
    );
    doc.apply(&tx, EditKind::Isolated, NOW).unwrap();
}
fn record(plan: EditPlan, documents: &mut Documents) -> WorkspaceHistory {
    let mut history = WorkspaceHistory::default();
    history.record(Application::apply(plan, documents, NOW).unwrap());
    history
}
fn remove_external_stamp(path: &Path, text: &str) {
    tempest_project::atomic::write(path, text.as_bytes()).unwrap();
}

#[test]
fn resolves_utf16_and_utf8_coordinates_after_astral_text() {
    let project = Project::new();
    let path = project.write("encoded.ts", "😀old");
    for (encoding, start, end) in [(Encoding::Utf16, 2, 5), (Encoding::Utf8, 4, 7)] {
        let plan = project
            .resolve_with(
                vec![edit(&path, vec![replace(0, start, end, "new")])],
                encoding,
                &Sources::default(),
            )
            .unwrap();
        assert_eq!(plan.files[0].changes, [Change::new(4..7, "new")]);
    }
}

#[test]
fn rejects_grapheme_splits_and_out_of_line_offsets() {
    let project = Project::new();
    let path = project.write("graphemes.ts", "e\u{301}\nnext");
    for range in [
        replace(0, 1, 2, "bad"),
        replace(0, 99, 99, "bad"),
        replace(3, 0, 0, "bad"),
    ] {
        assert_eq!(
            project
                .resolve_with(
                    vec![edit(&path, vec![range])],
                    Encoding::Utf16,
                    &Sources::default()
                )
                .unwrap_err(),
            PlanError::InvalidRange(path.clone())
        );
    }
    let ascii = project.write("ascii.ts", "ab\nnext");
    for encoding in [Encoding::Utf8, Encoding::Utf16] {
        let resolve =
            |edits| project.resolve_with(vec![edit(&ascii, edits)], encoding, &Sources::default());
        assert_eq!(
            resolve(vec![replace(0, 3, 3, "!")]).unwrap_err(),
            PlanError::InvalidRange(ascii.clone())
        );
        let plan = resolve(vec![replace(0, 2, 2, "!"), replace(1, 0, 0, "+")]).unwrap();
        assert_eq!(
            plan.files[0].changes,
            [Change::new(2..2, "!"), Change::new(3..3, "+")]
        );
    }
}

#[test]
fn composes_sequential_edits_into_one_ordered_base_change_list() {
    let project = Project::new();
    let path = project.write("compose.ts", "a b c\n");
    let plan = project.resolve(vec![
        edit(&path, vec![replace(0, 0, 1, "alpha")]),
        edit(
            &path,
            vec![replace(0, 8, 9, "gamma"), replace(0, 6, 7, "beta")],
        ),
    ]);
    assert_eq!(plan.files.len(), 1);
    assert_eq!(
        plan.files[0].changes,
        [
            Change::new(0..1, "alpha"),
            Change::new(2..3, "beta"),
            Change::new(4..5, "gamma"),
        ]
    );
    Application::apply(plan, &mut Documents::default(), NOW).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"alpha beta gamma\n");
}

#[test]
fn ordered_inserts_can_share_the_start_of_a_replacement() {
    let project = Project::new();
    let path = project.write("ordered.ts", "old");
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let plan = project
        .resolve_with(
            vec![edit(
                &path,
                vec![
                    replace(0, 0, 0, "first "),
                    replace(0, 0, 0, "second "),
                    replace(0, 0, 3, "new"),
                ],
            )],
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    let mut preview = Preview::new(plan.clone());
    assert!(preview.toggle(2));
    let selected = preview.plan();
    assert_eq!(
        selected.files[0].changes,
        [Change::new(0..0, "first "), Change::new(0..3, "new")]
    );
    let mut history = record(plan, &mut documents);
    assert_eq!(open_text(&documents, id), "first second new");
    assert_eq!(fs::read(&path).unwrap(), b"first second new");
    history
        .replay(&mut documents, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"old");
    history
        .replay(&mut documents, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"first second new");
}

#[test]
fn overlapping_edits_reject_the_entire_plan() {
    let project = Project::new();
    let path = project.write("overlap.ts", "a b c");
    for ops in [
        vec![edit(
            &path,
            vec![replace(0, 0, 3, "one"), replace(0, 2, 5, "two")],
        )],
        vec![
            edit(&path, vec![replace(0, 0, 1, "alpha")]),
            edit(&path, vec![replace(0, 2, 3, "bad")]),
        ],
        vec![edit(
            &path,
            vec![replace(0, 0, 1, "alpha"), replace(0, 1, 1, "bad")],
        )],
    ] {
        assert_eq!(
            project
                .resolve_with(ops, Encoding::Utf16, &Sources::default())
                .unwrap_err(),
            PlanError::Overlap(path.clone())
        );
        assert_eq!(fs::read(&path).unwrap(), b"a b c");
    }
}

#[test]
fn rejects_unacknowledged_protocol_versions_and_queued_edits() {
    let project = Project::new();
    let path = project.write("versions.ts", "abc");
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let initial = documents.get(id).unwrap().version;
    let request = |version| {
        vec![Operation::Edit {
            uri: uri(&path),
            version,
            edits: vec![replace(0, 0, 1, "A")],
        }]
    };
    let sources = Sources::capture(&documents, |_| Some((initial, 4)));
    assert!(
        project
            .resolve_with(request(Some(4)), Encoding::Utf16, &sources)
            .is_ok()
    );
    assert_eq!(
        project
            .resolve_with(request(Some(3)), Encoding::Utf16, &sources)
            .unwrap_err(),
        PlanError::Stale(path.clone())
    );
    assert_eq!(
        project
            .resolve_with(request(Some(4)), Encoding::Utf16, &Sources::default())
            .unwrap_err(),
        PlanError::Stale(path.clone())
    );

    documents.get_mut(id).unwrap().lsp_edits = Some(Vec::new());
    change_open(&mut documents, id, "abc!");
    let sources = Sources::capture(&documents, |_| Some((initial, 4)));
    assert_eq!(
        project
            .resolve_with(request(None), Encoding::Utf16, &sources)
            .unwrap_err(),
        PlanError::Stale(path.clone())
    );
    documents
        .get_mut(id)
        .unwrap()
        .apply(DocumentEdit::Undo, EditKind::Isolated, NOW)
        .unwrap();
    documents
        .get_mut(id)
        .unwrap()
        .lsp_edits
        .as_mut()
        .unwrap()
        .clear();
    assert_eq!(open_text(&documents, id), "abc");
    let sources = Sources::capture(&documents, |_| Some((initial, 4)));
    assert_eq!(
        project
            .resolve_with(request(Some(4)), Encoding::Utf16, &sources)
            .unwrap_err(),
        PlanError::Stale(path.clone())
    );
    assert!(
        project
            .resolve_with(request(None), Encoding::Utf16, &sources)
            .is_ok()
    );
}

#[test]
fn delete_and_existing_rename_destination_are_blocking() {
    let project = Project::new();
    let first = project.write("first.ts", "a");
    let second = project.write("second.ts", "b");
    let plan = project.resolve(vec![
        Operation::Delete { uri: uri(&first) },
        rename(&first, &second),
    ]);
    assert_eq!(plan.conflicts.len(), 2);
    assert!(plan.conflicts.iter().all(|item| item.blocking));
    assert_eq!(plan.conflicts[0].path, first);
    assert!(plan.conflicts[0].reason.contains("Delete"));
    assert_eq!(plan.conflicts[1].path, second);
    assert!(plan.conflicts[1].reason.contains("exists"));
    assert!(Application::apply(plan, &mut Documents::default(), NOW).is_err());
    assert_eq!(fs::read(first).unwrap(), b"a");
    assert_eq!(fs::read(second).unwrap(), b"b");
}

#[cfg(unix)]
#[test]
fn canonical_root_accepts_aliases_and_refuses_symlink_escape_and_create_parent() {
    use std::os::unix::fs::symlink;
    let project = Project::new();
    let outside = Project::new();
    let path = project.write("inside.ts", "ok");
    let foreign = outside.write("outside.ts", "keep");
    let root_alias = outside.root.join("alias");
    symlink(&project.root, &root_alias).unwrap();
    let contained = resolve(
        &WorkspaceEdit {
            operations: vec![edit(&path, vec![replace(0, 0, 2, "yes")])],
            ..Default::default()
        },
        Encoding::Utf16,
        &Sources::default(),
        &root_alias,
    )
    .unwrap();
    assert!(contained.conflicts.is_empty());

    symlink(&outside.root, project.root.join("linked")).unwrap();
    let escaped = project.root.join("linked");
    let plan = project.resolve(vec![
        edit(&foreign, vec![replace(0, 0, 4, "bad")]),
        Operation::Edit {
            uri: format!("{}/linked/outside.ts", uri(&project.root)),
            version: None,
            edits: vec![replace(0, 0, 4, "bad")],
        },
        create(&escaped.join("new.ts")),
    ]);
    assert_eq!(plan.conflicts.len(), 3);
    assert!(
        plan.conflicts
            .iter()
            .all(|item| item.blocking && item.reason.contains("outside the project root"))
    );
    assert!(Application::apply(plan, &mut Documents::default(), NOW).is_err());
    assert!(!outside.root.join("new.ts").exists());
    assert_eq!(fs::read(foreign).unwrap(), b"keep");
}

#[test]
fn disk_file_above_open_limit_is_a_blocking_conflict() {
    let project = Project::new();
    let path = project.root.join("huge.ts");
    fs::File::create(&path)
        .unwrap()
        .set_len(crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes + 1)
        .unwrap();
    let plan = project.resolve(vec![edit(&path, vec![replace(0, 0, 0, "skip")])]);
    assert_eq!(plan.conflicts.len(), 1);
    assert!(plan.conflicts[0].blocking);
    assert!(plan.conflicts[0].reason.contains(&format!(
        "limit is {}",
        crate::state::file_policy::FILE_THRESHOLDS.max_file_bytes
    )));
    assert!(plan.files.is_empty());
}

#[test]
fn invalid_utf8_and_read_only_files_are_blocked() {
    let project = Project::new();
    let invalid = project.write(
        "invalid.ts",
        include_bytes!("../../../../../fixtures/ts-sample/bad-utf8.ts"),
    );
    let readonly = project.write("readonly.ts", "a");
    let mut permissions = fs::metadata(&readonly).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&readonly, permissions).unwrap();
    let plan = project.resolve(vec![
        edit(&invalid, vec![replace(0, 0, 0, "x")]),
        edit(&readonly, vec![replace(0, 0, 0, "x")]),
    ]);
    assert_eq!(plan.conflicts.len(), 2);
    assert!(plan.conflicts[0].blocking && plan.conflicts[0].reason.contains("invalid UTF-8"));
    assert!(plan.conflicts[1].blocking && plan.conflicts[1].reason.contains("read-only"));
}

#[test]
fn changed_clean_open_baseline_is_refused_during_resolution_and_apply() {
    let project = Project::new();
    let path = project.write("baseline.ts", "first");
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let edits = vec![edit(&path, vec![replace(0, 0, 5, "other")])];
    let plan = project
        .resolve_with(
            edits.clone(),
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    let old_mtime = fs::metadata(&path).unwrap().modified().unwrap();
    remove_external_stamp(&path, "external edit");
    fs::File::open(&path)
        .unwrap()
        .set_modified(old_mtime - Duration::from_secs(1))
        .unwrap();
    assert!(Application::apply(plan, &mut documents, NOW).is_err());
    let conflicted = project
        .resolve_with(
            edits,
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    assert!(
        conflicted.conflicts[0].blocking
            && conflicted.conflicts[0]
                .reason
                .contains("Open file changed on disk")
    );
    assert_eq!(open_text(&documents, id), "first");
    assert_eq!(fs::read(path).unwrap(), b"external edit");
}

fn refute_endings(bytes: &[u8]) {
    let project = Project::new();
    let path = project.write("endings.ts", bytes);
    let plan = project.resolve(vec![edit(&path, vec![replace(0, 0, 1, "x")])]);
    assert_eq!(plan.conflicts.len(), 1);
    assert!(plan.conflicts[0].blocking);
    assert!(
        plan.conflicts[0]
            .reason
            .contains("Save with consistent line endings")
    );
    assert!(Application::apply(plan, &mut Documents::default(), NOW).is_err());
    assert_eq!(fs::read(path).unwrap(), bytes);
}
#[test]
fn mixed_line_endings_are_refused_without_writing() {
    refute_endings(b"a\r\nb\nc\r\n");
}
#[test]
fn lone_cr_line_endings_are_refused_without_writing() {
    refute_endings(b"a\rb\rc");
}

#[test]
fn clean_open_mixed_line_endings_are_refused_without_writing() {
    let project = Project::new();
    let original = b"a\r\nb\nc\r\n";
    let path = project.write("endings.ts", original);
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let plan = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 1, "x")])],
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    assert!(Application::apply(plan, &mut documents, NOW).is_err());
    assert_eq!(open_text(&documents, id), "a\nb\nc\n");
    assert_eq!(fs::read(path).unwrap(), original);
}

#[test]
fn crlf_apply_undo_and_redo_round_trip_exact_disk_bytes() {
    let project = Project::new();
    let path = project.write("crlf.ts", b"a\r\nb\r\n");
    let mut docs = Documents::default();
    let mut history = record(
        project.resolve(vec![edit(&path, vec![replace(1, 0, 1, "bb")])]),
        &mut docs,
    );
    assert_eq!(fs::read(&path).unwrap(), b"a\r\nbb\r\n");
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"a\r\nb\r\n");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"a\r\nbb\r\n");
}

#[test]
fn consecutive_workspace_entries_rebase_their_own_disk_stamps() {
    let project = Project::new();
    let open_path = project.write("open.ts", "a");
    let disk_path = project.write("disk.ts", "a");
    let mut docs = Documents::default();
    let id = open(&mut docs, &open_path);
    let mut history = WorkspaceHistory::default();
    for text in ["b", "c"] {
        let plan = project
            .resolve_with(
                vec![
                    edit(&open_path, vec![replace(0, 0, 1, text)]),
                    edit(&disk_path, vec![replace(0, 0, 1, text)]),
                ],
                Encoding::Utf16,
                &Sources::capture(&docs, |_| None),
            )
            .unwrap();
        history.record(Application::apply(plan, &mut docs, NOW).unwrap());
    }
    for (direction, bytes) in [
        (Direction::Undo, b"b"),
        (Direction::Undo, b"a"),
        (Direction::Redo, b"b"),
        (Direction::Redo, b"c"),
    ] {
        history.replay(&mut docs, direction, false, NOW).unwrap();
        assert_eq!(fs::read(&open_path).unwrap(), bytes);
        assert_eq!(fs::read(&disk_path).unwrap(), bytes);
        assert_eq!(open_text(&docs, id).as_bytes(), bytes);
    }
}

#[test]
fn write_failure_partway_rolls_back_open_and_exact_earlier_disk_bytes() {
    let project = Project::new();
    let open_path = project.write("open.ts", "before");
    let first = project.write("first.ts", b"a\r\nb\r\n");
    let second = project.write("second.ts", "b");
    let mut docs = Documents::default();
    let id = open(&mut docs, &open_path);
    let sources = Sources::capture(&docs, |_| None);
    let plan = project
        .resolve_with(
            vec![
                edit(&open_path, vec![replace(0, 0, 6, "working")]),
                edit(&first, vec![replace(0, 0, 1, "A")]),
                edit(&second, vec![replace(0, 0, 1, "B")]),
            ],
            Encoding::Utf16,
            &sources,
        )
        .unwrap();
    let mut application = Application::begin(plan, &mut docs, NOW).unwrap();
    let mut permissions = fs::metadata(&second).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&second, permissions).unwrap();
    assert_eq!(
        application.write_disk().unwrap_err().conflicts[0].path,
        second
    );
    assert_eq!(fs::read(&first).unwrap(), b"A\r\nb\r\n");
    assert!(application.rollback(&mut docs, NOW).is_empty());
    assert_eq!(fs::read(first).unwrap(), b"a\r\nb\r\n");
    assert_eq!(fs::read(second).unwrap(), b"b");
    assert_eq!(open_text(&docs, id), "before");
}

#[cfg(unix)]
fn with_parent_sync_denied(path: &Path, test: impl FnOnce()) {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().unwrap();
    let original = fs::metadata(parent).unwrap().permissions();
    fs::set_permissions(parent, fs::Permissions::from_mode(0o300)).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Privileged test runners cannot trigger the permission error.
        if fs::File::open(parent).is_err() {
            let probe = parent.join("sync-probe");
            assert!(tempest_project::atomic::write(&probe, b"published").is_err());
            assert_eq!(fs::read(&probe).unwrap(), b"published");
            fs::remove_file(probe).unwrap();
            test();
        }
    }));
    fs::set_permissions(parent, original).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[cfg(unix)]
#[test]
fn autosave_parent_sync_failure_restores_the_published_open_file() {
    let project = Project::new();
    let path = project.write("apply.ts", "old");
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let plan = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 3, "new")])],
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    with_parent_sync_denied(&path, || {
        assert!(Application::apply(plan, &mut documents, NOW).is_err());
        assert_eq!(open_text(&documents, id), "old");
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(!documents.get(id).unwrap().dirty);
    });
}

#[cfg(unix)]
#[test]
fn undo_and_redo_parent_sync_failure_restore_the_published_open_file() {
    let project = Project::new();
    let path = project.write("replay.ts", "old");
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let plan = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 3, "new")])],
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    let mut history = record(plan, &mut documents);
    for (direction, text) in [(Direction::Undo, "new"), (Direction::Redo, "old")] {
        with_parent_sync_denied(&path, || {
            assert!(
                history
                    .replay(&mut documents, direction, false, NOW)
                    .is_err()
            );
            assert_eq!(open_text(&documents, id), text);
            assert_eq!(fs::read(&path).unwrap(), text.as_bytes());
            assert!(!documents.get(id).unwrap().dirty);
        });
        history
            .replay(&mut documents, direction, false, NOW)
            .unwrap();
    }
}

#[test]
fn open_file_uses_one_isolated_group_and_resaves_on_undo_and_redo() {
    let project = Project::new();
    let path = project.write("auto.ts", "a b\r\n");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let sources = Sources::capture(&docs, |_| None);
    let plan = project
        .resolve_with(
            vec![edit(
                &path,
                vec![replace(0, 0, 1, "A"), replace(0, 2, 3, "B")],
            )],
            Encoding::Utf16,
            &sources,
        )
        .unwrap();
    let mut history = record(plan, &mut docs);
    let doc = docs.get(id).unwrap();
    assert!(
        history
            .candidate(id, doc.history.version(), Direction::Undo)
            .is_some()
    );
    assert!(!doc.dirty);
    assert_eq!(fs::read(&path).unwrap(), b"A B\r\n");
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert!(!docs.get(id).unwrap().history.can_undo());
    assert!(!docs.get(id).unwrap().dirty);
    assert_eq!(open_text(&docs, id), "a b\n");
    assert_eq!(fs::read(&path).unwrap(), b"a b\r\n");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(open_text(&docs, id), "A B\n");
    assert_eq!(fs::read(&path).unwrap(), b"A B\r\n");
}

#[test]
fn already_dirty_open_member_stays_unsaved_through_replay() {
    let project = Project::new();
    let path = project.write("dirty.ts", "disk");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    change_open(&mut docs, id, "changed");
    let plan = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 1, "C")])],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut history = record(plan, &mut docs);
    assert_eq!(fs::read(&path).unwrap(), b"disk");
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(open_text(&docs, id), "changed");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert!(docs.get(id).unwrap().dirty);
    assert_eq!(open_text(&docs, id), "Changed");
    assert_eq!(fs::read(path).unwrap(), b"disk");
}

#[test]
fn changed_members_require_undo_others_and_are_omitted_from_redo() {
    let project = Project::new();
    let open_path = project.write("open.ts", "a");
    let changed_disk = project.write("disk.ts", "b");
    let other = project.write("other.ts", "c");
    let mut docs = Documents::default();
    let id = open(&mut docs, &open_path);
    let plan = project
        .resolve_with(
            vec![
                edit(&open_path, vec![replace(0, 0, 1, "A")]),
                edit(&changed_disk, vec![replace(0, 0, 1, "B")]),
                edit(&other, vec![replace(0, 0, 1, "C")]),
            ],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut history = record(plan, &mut docs);
    change_open(&mut docs, id, "newer");
    remove_external_stamp(&changed_disk, "changed externally");
    let version = docs.get(id).unwrap().history.version();
    assert!(history.candidate(id, version, Direction::Undo).is_none());
    let errors = history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap_err()
        .conflicts;
    assert_eq!(
        errors.iter().map(|error| &error.path).collect::<Vec<_>>(),
        [&open_path, &changed_disk]
    );
    assert_eq!(fs::read(&other).unwrap(), b"C");
    assert_eq!(
        history
            .replay(&mut docs, Direction::Undo, true, NOW)
            .unwrap(),
        errors
    );
    assert_eq!(fs::read(&other).unwrap(), b"c");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"C");
    assert_eq!(open_text(&docs, id), "newer");
    assert_eq!(fs::read(&changed_disk).unwrap(), b"changed externally");
}

#[test]
fn autosaved_member_disk_change_is_a_replay_conflict() {
    let project = Project::new();
    let path = project.write("auto.ts", "a");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let plan = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 1, "A")])],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut history = record(plan, &mut docs);
    remove_external_stamp(&path, "elsewhere");
    let error = history
        .replay(&mut docs, Direction::Undo, true, NOW)
        .unwrap_err();
    assert_eq!(error.conflicts[0].path, path);
    assert_eq!(open_text(&docs, id), "A");
    assert_eq!(fs::read(path).unwrap(), b"elsewhere");
}

#[test]
fn closed_open_member_replays_on_disk_if_the_saved_bytes_match() {
    let project = Project::new();
    let path = project.write("closed.ts", "a");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let plan = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 1, "A")])],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut history = record(plan, &mut docs);
    docs.close(id);
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"a");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"A");
}

#[test]
fn extract_and_rename_can_continue_the_same_workspace_entry() {
    let project = Project::new();
    let path = project.write("continue.ts", "name");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let first = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 0, 0, "let ")])],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut history = record(first, &mut docs);
    let second = project
        .resolve_with(
            vec![edit(&path, vec![replace(0, 4, 8, "renamed")])],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    assert!(history.continue_entry(Application::apply(second, &mut docs, NOW).unwrap()));
    assert_eq!(open_text(&docs, id), "let renamed");
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(open_text(&docs, id), "name");
    assert_eq!(fs::read(&path).unwrap(), b"name");
    assert!(history.newest(Direction::Undo).is_none());
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"let renamed");
}

#[cfg(target_os = "macos")]
#[test]
fn merge_resolution_tabs_block_workspace_writes_and_renames() {
    use crate::state::{git_view::GitView, merge::MergeTab};
    use tempest_git::{ConflictKind, Entry as GitEntry};

    let project = Project::new();
    let path = project.write("conflicted.ts", "old");
    let edits = || vec![edit(&path, vec![replace(0, 0, 3, "new")])];
    let mut documents = Documents::default();
    let mut history = record(project.resolve(edits()), &mut documents);
    let apply_plan = project.resolve(vec![edit(&path, vec![replace(0, 0, 3, "different")])]);
    let rename_plan = project.resolve(vec![rename(&path, &project.root.join("moved.ts"))]);
    let (buffer, merge) = MergeTab::from_sides(
        GitEntry::Conflicted {
            path: "conflicted.ts".into(),
            kind: ConflictKind::BothModified,
            stages: Default::default(),
        },
        b"ours".to_vec(),
        b"theirs".to_vec(),
    );
    let id = documents.open_view(path.clone(), GitView::Merge(merge));
    documents.get_mut(id).unwrap().buffer = Some(buffer);
    let captured = project
        .resolve_with(
            edits(),
            Encoding::Utf16,
            &Sources::capture(&documents, |_| None),
        )
        .unwrap();
    assert!(captured.has_blocking_conflict());
    let write_error = Application::apply(apply_plan, &mut documents, NOW)
        .err()
        .expect("merge tab should block applying edits");
    let rename_error = Application::apply(rename_plan, &mut documents, NOW)
        .err()
        .expect("merge tab should block the rename");
    let undo_error = history
        .replay(&mut documents, Direction::Undo, false, NOW)
        .unwrap_err();
    for error in [write_error, rename_error, undo_error] {
        assert!(
            error.to_string().contains("merge resolution tab"),
            "{error}"
        );
    }
    assert_eq!(fs::read(path).unwrap(), b"new");
}

#[cfg(target_os = "macos")]
#[test]
fn renamed_files_carry_parked_breakpoints_through_undo_and_redo() {
    let project = Project::new();
    let old = project.write("old.ts", "before");
    let new = project.root.join("new.ts");
    let mut documents = Documents::default();
    let mut breakpoints = crate::state::breakpoints::Lines::default();
    breakpoints.toggle(0);
    documents.breakpoints.park(old.clone(), breakpoints);
    let mut history = record(project.resolve(vec![rename(&old, &new)]), &mut documents);
    let parked_path =
        |documents: &Documents| documents.breakpoints.parked().next().unwrap().0.to_owned();
    assert_eq!(parked_path(&documents), new);
    history
        .replay(&mut documents, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(parked_path(&documents), old);
    history
        .replay(&mut documents, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(parked_path(&documents), new);
}

#[cfg(target_os = "macos")]
#[test]
fn rename_and_text_edits_replay_with_the_open_document_retargeted() {
    let project = Project::new();
    let old = project.write("old.ts", "before");
    let new = project.root.join("new.ts");
    let mut docs = Documents::default();
    let id = open(&mut docs, &old);
    let plan = project
        .resolve_with(
            vec![
                rename(&old, &new),
                Operation::Edit {
                    uri: future_uri(&new),
                    version: None,
                    edits: vec![replace(0, 0, 6, "after")],
                },
            ],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut history = record(plan, &mut docs);
    assert!(!old.exists());
    assert_eq!(docs.get(id).unwrap().path, new);
    assert_eq!(fs::read(&new).unwrap(), b"after");
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert!(!new.exists());
    assert_eq!(docs.get(id).unwrap().path, old);
    assert_eq!(fs::read(&old).unwrap(), b"before");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(docs.get(id).unwrap().path, new);
    assert_eq!(fs::read(new).unwrap(), b"after");
}

#[cfg(target_os = "macos")]
#[test]
fn changed_rename_destination_blocks_history_replay() {
    let project = Project::new();
    let old = project.write("old.ts", "before");
    let new = project.root.join("new.ts");
    let mut docs = Documents::default();
    let mut history = record(project.resolve(vec![rename(&old, &new)]), &mut docs);
    remove_external_stamp(&new, "external");
    let err = history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap_err();
    assert_eq!(err.conflicts[0].path, new);
    assert!(!old.exists());
    assert_eq!(fs::read(new).unwrap(), b"external");
}

#[cfg(target_os = "macos")]
#[test]
fn unchanged_create_is_trashed_on_undo_and_recreated_on_redo() {
    let project = Project::new();
    let name = format!(
        "tempest-refactor-{}.ts",
        project.root.file_name().unwrap().to_str().unwrap()
    );
    let path = project.root.join(name);
    let mut docs = Documents::default();
    let plan = project.resolve(vec![
        create(&path),
        Operation::Edit {
            uri: future_uri(&path),
            version: None,
            edits: vec![replace(0, 0, 0, "created")],
        },
    ]);
    let mut history = record(plan, &mut docs);
    assert_eq!(fs::read(&path).unwrap(), b"created");
    let id = open(&mut docs, &path);
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert!(!path.exists());
    assert!(docs.get(id).is_none());
    let trashed = super::history::TRASHED
        .with(|path| path.take())
        .expect("Trash destination");
    assert_eq!(fs::read(&trashed).unwrap(), b"created");
    fs::remove_file(trashed).unwrap();
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(path).unwrap(), b"created");
}

#[cfg(target_os = "macos")]
#[test]
fn staged_create_can_be_undone_and_redone_after_a_later_edit() {
    let project = Project::new();
    let name = format!(
        "tempest-refactor-{}.ts",
        project.root.file_name().unwrap().to_str().unwrap()
    );
    let path = project.root.join(name);
    let source = project.write("source.ts", "before");
    let mut docs = Documents::default();
    let plan = project.resolve(vec![
        edit(&source, vec![replace(0, 0, 6, "after")]),
        create(&path),
        Operation::Edit {
            uri: future_uri(&path),
            version: None,
            edits: vec![replace(0, 0, 0, "export {};")],
        },
    ]);
    let mut history = record(plan, &mut docs);
    let later = project.resolve(vec![edit(
        &path,
        vec![replace(0, 0, 10, "export const x = 1;")],
    )]);
    history.record(Application::apply(later, &mut docs, NOW).unwrap());
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"export {};");
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&source).unwrap(), b"before");
    assert!(!path.exists());
    let trashed = super::history::TRASHED.with(|path| path.take()).unwrap();
    fs::remove_file(trashed).unwrap();
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"export {};");
    history
        .replay(&mut docs, Direction::Redo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"export const x = 1;");
    assert_eq!(fs::read(source).unwrap(), b"after");
}

#[cfg(target_os = "macos")]
#[test]
fn failed_resource_operation_rolls_back_the_prior_rename_and_text() {
    let project = Project::new();
    let old = project.write("old.ts", "a");
    let renamed = project.root.join("new.ts");
    let created = project.root.join("created.ts");
    let mut documents = Documents::default();
    let plan = project.resolve(vec![
        edit(&old, vec![replace(0, 0, 1, "A")]),
        rename(&old, &renamed),
        create(&created),
    ]);
    let mut application = Application::begin(plan, &mut documents, NOW).unwrap();
    application.write_disk().unwrap();
    fs::write(&created, "appeared").unwrap();
    assert_eq!(
        application.apply_ops().unwrap_err().conflicts[0].path,
        created
    );
    assert!(renamed.exists());
    assert!(application.rollback(&mut documents, NOW).is_empty());
    assert!(!renamed.exists());
    assert_eq!(fs::read(old).unwrap(), b"a");
    assert_eq!(fs::read(created).unwrap(), b"appeared");
}

#[cfg(target_os = "macos")]
#[test]
fn externally_changed_create_is_never_trashed() {
    let project = Project::new();
    let path = project.root.join("created.ts");
    let mut docs = Documents::default();
    let mut history = record(project.resolve(vec![create(&path)]), &mut docs);
    remove_external_stamp(&path, "keep");
    assert!(
        history
            .replay(&mut docs, Direction::Undo, true, NOW)
            .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), b"keep");
}

#[test]
fn preview_excludes_edits_and_files_but_keeps_resource_ops() {
    let project = Project::new();
    let path = project.write("preview.ts", "a b");
    let create_at = project.root.join("created.ts");
    let mut preview = Preview::new(project.resolve(vec![
        edit(&path, vec![replace(0, 0, 1, "A"), replace(0, 2, 3, "B")]),
        create(&create_at),
    ]));
    assert_eq!(
        preview.rows(),
        [
            Row::File(0),
            Row::Edit { file: 0, change: 0 },
            Row::Edit { file: 0, change: 1 },
            Row::Operation(0)
        ]
    );
    assert!(!preview.toggle(3));
    assert!(preview.toggle(1));
    assert_eq!(preview.plan().files[0].changes, [Change::new(2..3, "B")]);
    assert!(preview.toggle(0));
    assert!(preview.toggle(0));
    assert!(preview.plan().files.is_empty());
    assert_eq!(preview.plan().ops, [FsOp::Create { path: create_at }]);
}

#[test]
fn preview_diffs_only_selected_files_from_snapshot_and_invalidates_only_toggles() {
    let project = Project::new();
    let path = project.write("preview.ts", "old");
    let second = project.write("second.ts", "start");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let plan = project
        .resolve_with(
            vec![
                edit(&path, vec![replace(0, 0, 3, "new")]),
                edit(&second, vec![replace(0, 0, 5, "end")]),
            ],
            Encoding::Utf16,
            &Sources::capture(&docs, |_| None),
        )
        .unwrap();
    let mut preview = Preview::new(plan);
    change_open(&mut docs, id, "live");
    assert_eq!(preview.diff_count, 0);
    let diff = preview.diff(0).unwrap();
    let lines = diff.hunks[0]
        .lines
        .iter()
        .map(|line| line.content.as_slice())
        .collect::<Vec<_>>();
    assert_eq!(lines, [b"old", b"new"]);
    assert_eq!(preview.diff_count, 1);
    preview.diff(0).unwrap();
    assert_eq!(preview.diff_count, 1);
    preview.diff(1).unwrap();
    assert_eq!(preview.diff_count, 2);
    assert!(preview.toggle(1));
    assert!(preview.diff(0).unwrap().hunks.is_empty());
    preview.diff(1).unwrap();
    assert_eq!(preview.diff_count, 3);
}

#[test]
fn byte_edits_share_overlap_and_grapheme_checks() {
    let project = Project::new();
    let path = project.write("eslint.ts", "é b");
    let key = DocumentKey::new(&path).unwrap();
    let sources = Sources::default();
    assert!(matches!(
        resolve_bytes(
            &key,
            None,
            vec![Change::new(1..2, "x")],
            &sources,
            &project.root
        ),
        Err(PlanError::InvalidRange(_))
    ));
    assert!(matches!(
        resolve_bytes(
            &key,
            None,
            vec![Change::new(0..2, "x"), Change::new(2..2, "!")],
            &sources,
            &project.root
        ),
        Err(PlanError::Overlap(_))
    ));
    let plan = resolve_bytes(
        &key,
        None,
        vec![Change::new(0..2, "x")],
        &sources,
        &project.root,
    )
    .unwrap();
    Application::apply(plan, &mut Documents::default(), NOW).unwrap();
    assert_eq!(fs::read(path).unwrap(), b"x b");
}

#[test]
fn edit_and_replacement_byte_limits_reject_oversized_plans() {
    let project = Project::new();
    let path = project.write("limit.ts", "a");
    let sources = Sources::default();
    for edits in [
        vec![replace(0, 0, 0, "A"); 50_001],
        vec![replace(0, 0, 0, &"A".repeat(32 * 1024 * 1024 + 1))],
    ] {
        assert_eq!(
            project
                .resolve_with(vec![edit(&path, edits)], Encoding::Utf16, &sources)
                .unwrap_err(),
            PlanError::Limit
        );
    }
    assert_eq!(fs::read(path).unwrap(), b"a");
}

#[test]
fn change_annotation_preserves_label_and_confirmation() {
    let project = Project::new();
    let path = project.write("annotated.ts", "a");
    let mut replacement = replace(0, 0, 1, "A");
    replacement.annotation = Some("review".into());
    let edit = WorkspaceEdit {
        operations: vec![edit(&path, vec![replacement])],
        annotations: [(
            "review".into(),
            Annotation {
                label: "Change exported name".into(),
                needs_confirmation: true,
                description: Some("Check external callers".into()),
            },
        )]
        .into(),
    };
    let plan = resolve(&edit, Encoding::Utf16, &Sources::default(), &project.root).unwrap();
    assert_eq!(
        plan.files[0].annotation.as_deref(),
        Some("Change exported name")
    );
    assert_eq!(
        plan.conflicts,
        [Conflict {
            blocking: false,
            path,
            reason: "Check external callers".into()
        }]
    );
}

#[test]
fn preview_scale_resolves_once_per_file_and_indexes_rows_once_per_lookup() {
    let project = Project::new();
    let mut operations = Vec::new();
    for i in 0..500 {
        let path = project.write(&format!("{i}.ts"), "a ".repeat(20));
        operations.push(edit(
            &path,
            (0..20).map(|j| replace(0, j * 2, j * 2 + 1, "A")).collect(),
        ));
    }
    super::plan::FILE_RESOLVES.with(|count| count.set(0));
    let start = Instant::now();
    let preview = Preview::new(project.resolve(operations));
    assert_eq!(preview.rows().len(), 10_500);
    for index in (0..10_500).rev() {
        let file = index / 21;
        let within = index % 21;
        let expected = if within == 0 {
            Row::File(file)
        } else {
            Row::Edit {
                file,
                change: within - 1,
            }
        };
        assert_eq!(preview.row(index), Some(expected));
    }
    assert_eq!(preview.row_reads.get(), 10_500);
    assert_eq!(preview.diff_count, 0);
    super::plan::FILE_RESOLVES.with(|count| assert_eq!(count.get(), 500));
    if cfg!(debug_assertions) {
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "resolve and preview took {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn annotated_resource_requires_confirmation_before_the_public_apply_path() {
    let project = Project::new();
    let old = project.write("old.ts", "a");
    let new = project.root.join("new.ts");
    let created = project.root.join("created.ts");
    let edit = tempest_lsp::workspace_edit::parse(&serde_json::json!({
        "documentChanges":[
            {"kind":"rename","oldUri":uri(&old),"newUri":future_uri(&new),"annotationId":"review"},
            {"kind":"create","uri":future_uri(&created),"annotationId":"review"}
        ],
        "changeAnnotations":{"review":{"label":"Check external callers","needsConfirmation":true}}
    }))
    .unwrap();
    let plan = resolve(&edit, Encoding::Utf16, &Sources::default(), &project.root).unwrap();
    let mut documents = Documents::default();
    assert!(
        Application::apply(plan.clone(), &mut documents, NOW).is_err(),
        "unconfirmed resources were applied"
    );
    assert!(old.exists() && !new.exists() && !created.exists());
    let preview = Preview::new(plan);
    assert_eq!(
        preview
            .rows()
            .iter()
            .filter(|row| matches!(row, Row::Conflict(_)))
            .count(),
        2
    );
    assert!(Application::apply(preview.plan(), &mut documents, NOW).is_err());
    Application::apply(preview.confirm_resource_changes(), &mut documents, NOW).unwrap();
    assert!(!old.exists() && new.exists() && created.exists());
}

#[test]
fn byte_file_planner_calls_each_snapshot_once_and_plans_creation_with_content() {
    let project = Project::new();
    let one = project.write("open.ts", "Disk");
    let two = project.write("unopened.ts", "Offline");
    let created = project.root.join("created.ts");
    let mut documents = Documents::default();
    let id = open(&mut documents, &one);
    change_open(&mut documents, id, "Open draft");
    let version = documents.get(id).unwrap().version;
    let sources = Sources::capture(&documents, |_| None);
    let mut visits = Vec::new();
    let plan = resolve_byte_files_with(
        [
            (one.clone(), Some(version)),
            (two.clone(), None),
            (two.clone(), None),
        ],
        vec![(created.clone(), "export const value = 1;\n".into())],
        &sources,
        &project.root,
        |path, before| {
            visits.push((path.to_owned(), before.serialize()));
            Ok(vec![Change::new(0..1, "_")])
        },
    )
    .unwrap();
    assert_eq!(
        visits,
        [
            (one.clone(), "Open draft".into()),
            (two.clone(), "Offline".into())
        ]
    );
    assert!(
        matches!(plan.files[0].target, Target::Open { id: target, version: before } if target == id && before == version)
    );
    assert!(matches!(plan.files[1].target, Target::Disk { .. }));
    assert_eq!(
        plan.ops,
        [FsOp::Create {
            path: created.clone()
        }]
    );
    assert_eq!(plan.files[2].key, FileKey::Created(created.clone()));
    assert_eq!(
        plan.files[2].changes,
        [Change::new(0..0, "export const value = 1;\n")]
    );
    assert!(!created.exists());
}

#[test]
fn byte_file_planner_refuses_a_stale_open_version_before_running_the_callback() {
    let project = Project::new();
    let path = project.write("open.ts", "const value = 1;");
    let mut documents = Documents::default();
    let id = open(&mut documents, &path);
    let version = documents.get(id).unwrap().version;
    change_open(&mut documents, id, "const value = 2;");
    let sources = Sources::capture(&documents, |_| None);
    assert_eq!(
        resolve_byte_files_with(
            [(path.clone(), Some(version))],
            Vec::new(),
            &sources,
            &project.root,
            |_, _| panic!("A stale snapshot must never reach the callback"),
        )
        .unwrap_err(),
        PlanError::Stale(path),
    );
}

#[test]
fn byte_file_planner_refuses_overlapping_changes_in_one_snapshot() {
    let project = Project::new();
    let path = project.write("overlap.ts", "const value = 1;");
    assert_eq!(
        resolve_byte_files_with(
            [(path.clone(), None)],
            Vec::new(),
            &Sources::default(),
            &project.root,
            |_, _| Ok(vec![Change::new(0..5, "let"), Change::new(4..8, "var")]),
        )
        .unwrap_err(),
        PlanError::Overlap(path),
    );
}

#[cfg(target_os = "macos")]
#[test]
fn delete_restores_the_trashed_file_and_replays_as_one_history_entry() {
    use std::os::unix::fs::PermissionsExt;
    let project = Project::new();
    let path = project.write("delete.ts", b"export const unused = 1;\r\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let mut plan = project.resolve(Vec::new());
    plan.push_delete(&path, &Sources::capture(&docs, |_| None))
        .unwrap();
    assert_eq!(plan.ops, [FsOp::Delete { path: path.clone() }]);
    let mut history = record(plan, &mut docs);
    assert!(!path.exists());
    assert!(docs.get(id).is_none());
    for direction in [Direction::Undo, Direction::Redo, Direction::Undo] {
        history.replay(&mut docs, direction, false, NOW).unwrap();
        if direction == Direction::Undo {
            assert_eq!(fs::read(&path).unwrap(), b"export const unused = 1;\r\n");
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o640
            );
        } else {
            assert!(!path.exists());
        }
    }
}

#[test]
#[cfg(target_os = "macos")]
fn delete_undo_restores_permissions_when_the_trash_item_is_gone() {
    use std::os::unix::fs::PermissionsExt;

    let project = Project::new();
    let path = project.write("private.ts", b"export const unused = 1;\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let mut docs = Documents::default();
    let mut plan = project.resolve(Vec::new());
    plan.push_delete(&path, &Sources::default()).unwrap();
    let entry = Application::apply(plan, &mut docs, NOW).unwrap();
    let trashed = entry.resources[0]
        .deleted
        .as_ref()
        .unwrap()
        .trashed
        .as_ref()
        .unwrap();
    fs::remove_file(trashed).unwrap();
    let mut history = WorkspaceHistory::default();
    history.record(entry);
    history
        .replay(&mut docs, Direction::Undo, false, NOW)
        .unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"export const unused = 1;\n");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn delete_refuses_dirty_tabs_both_when_planning_and_when_applying() {
    let project = Project::new();
    let path = project.write("dirty.ts", b"before");
    let mut docs = Documents::default();
    let id = open(&mut docs, &path);
    let mut plan = project.resolve(Vec::new());
    plan.push_delete(&path, &Sources::capture(&docs, |_| None))
        .unwrap();
    change_open(&mut docs, id, "unsaved");
    let mut later = project.resolve(Vec::new());
    assert!(
        later
            .push_delete(&path, &Sources::capture(&docs, |_| None))
            .is_err()
    );
    assert!(Application::apply(plan, &mut docs, NOW).is_err());
    assert_eq!(open_text(&docs, id), "unsaved");
    assert_eq!(fs::read(path).unwrap(), b"before");
}

#[test]
fn delete_rechecks_the_stamp_and_bytes_before_trashing() {
    let project = Project::new();
    let path = project.write("changed.ts", b"before");
    let mut plan = project.resolve(Vec::new());
    plan.push_delete(&path, &Sources::default()).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    let mut app = Application::begin(plan, &mut Documents::default(), NOW).unwrap();
    fs::write(&path, b"change").unwrap();
    fs::File::open(&path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert!(app.apply_ops().is_err());
    assert_eq!(fs::read(path).unwrap(), b"change");
}

#[cfg(unix)]
#[test]
fn delete_refuses_symlinks_and_paths_outside_the_project() {
    let project = Project::new();
    let other = Project::new();
    let location = other.write("other.ts", b"outside");
    let link = project.root.join("alias.ts");
    std::os::unix::fs::symlink(&location, &link).unwrap();
    let mut plan = project.resolve(Vec::new());
    for path in [&link, &location] {
        assert!(plan.push_delete(path, &Sources::default()).is_err());
    }
    assert!(plan.ops.is_empty());
}
