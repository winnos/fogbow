use std::{fs, os::unix::fs::symlink, path::Path, sync::Arc};

use gpui::{Entity, TestAppContext};
use tempest_git::{Entry, Head, Sequence};
use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};
use tempest_scopes::{BuiltIn, CONFIG_PATH, Membership, ScopeFile, ScopeRef};

use crate::{
    foundation::Foundation,
    scopes::changed_scope_names,
    state::{
        git::Ready,
        scopes::{Registry, Unavailable},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

fn write(root: &Path, source: &str) {
    let path = root.join(CONFIG_PATH);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, source).unwrap();
}

fn open_project(root: &Path, cx: &mut TestAppContext) -> Entity<Foundation> {
    cx.update(|app| {
        gpui_component::init(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    cx.add_window(|window, cx| {
        let mut view = Foundation::new(window, cx);
        view.open_project(root.to_owned(), cx);
        view
    })
    .root(cx)
    .unwrap()
}

fn names(view: &Foundation) -> Vec<&str> {
    view.scopes
        .users
        .iter()
        .map(|entry| entry.scope.name.as_str())
        .collect()
}

const TWO_SCOPES: &str =
    r#"{"scopes":[{"name":"Source","pattern":"src/**"},{"name":"Notes","pattern":"*.md"}]}"#;
const SCRIPTS: &str = r#"{"scopes":[{"name":"Scripts","pattern":"scripts/**"}]}"#;

#[gpui::test]
fn user_scopes_load_when_the_project_opens(cx: &mut TestAppContext) {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), TWO_SCOPES);
    let owner = open_project(project.path(), cx);
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        assert_eq!(names(view), ["Source", "Notes"]);
        let source = view
            .scope_membership(&ScopeRef::User("Source".into()))
            .unwrap();
        assert!(source.contains(Path::new("src/main.ts")));
        assert!(!source.contains(Path::new("docs/main.ts")));
    });
}

#[gpui::test]
fn user_scopes_load_in_an_untrusted_project(cx: &mut TestAppContext) {
    let project = tempfile::tempdir().unwrap();
    let support = tempfile::tempdir().unwrap();
    write(project.path(), TWO_SCOPES);
    let owner = open_project(project.path(), cx);
    owner.update(cx, |view, cx| {
        view.begin_folder_trust(support.path().to_owned(), cx)
    });
    cx.run_until_parked();
    owner.update(cx, |view, cx| {
        assert!(view.trust_dialog_visible());
        view.answer_folder_trust(false, cx);
        assert_eq!(view.server_trust(), Some(false));
        assert_eq!(names(view), ["Source", "Notes"]);
    });
    write(project.path(), SCRIPTS);
    owner.update(cx, |view, cx| view.load_scopes(cx));
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        assert_eq!(view.server_trust(), Some(false));
        assert_eq!(names(view), ["Scripts"]);
    });
}

#[gpui::test]
fn a_change_to_the_scopes_file_reloads_the_registry(cx: &mut TestAppContext) {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), TWO_SCOPES);
    let owner = open_project(project.path(), cx);
    cx.run_until_parked();
    write(project.path(), SCRIPTS);
    owner.update(cx, |view, cx| {
        view.scopes_file_changed(
            &[ProjectChange {
                path: CONFIG_PATH.into(),
                kind: ChangeKind::Changed,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    owner.read_with(cx, |view, _| assert_eq!(names(view), ["Scripts"]));
}

#[gpui::test]
fn saving_a_gitignored_scopes_document_reloads_the_registry(cx: &mut TestAppContext) {
    let mut work = crate::bookmarks_tests::Workbench::new(cx);
    fs::write(work.root.join(".gitignore"), format!("/{CONFIG_PATH}\n")).unwrap();
    write(&work.root, TWO_SCOPES);
    save_scopes_document(&mut work);
}

#[gpui::test]
fn saving_a_symlinked_scopes_document_reloads_the_registry(cx: &mut TestAppContext) {
    let mut work = crate::bookmarks_tests::Workbench::new(cx);
    let path = work.root.join(CONFIG_PATH);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let target = work.root.join("scope-source.json");
    fs::write(&target, TWO_SCOPES).unwrap();
    symlink(&target, &path).unwrap();
    save_scopes_document(&mut work);
    assert_eq!(fs::read_to_string(target).unwrap().trim(), SCRIPTS);
}

fn save_scopes_document(work: &mut crate::bookmarks_tests::Workbench) {
    use tempest_text::{Change, EditKind, SelectionSet, Transaction};

    let path = work.root.join(CONFIG_PATH);
    work.update(|view, _, cx| view.load_scopes(cx));
    work.read(|view, _| assert_eq!(names(view), ["Source", "Notes"]));
    work.open(&path);
    let id = work.id();
    work.update(|view, _, _| {
        let doc = view.documents.get_mut(id).unwrap();
        let tx = Transaction::new(
            vec![Change::new(0..TWO_SCOPES.len(), SCRIPTS)],
            doc.selections.clone(),
            SelectionSet::caret(0),
        );
        doc.apply(&tx, EditKind::Isolated, std::time::Duration::ZERO)
            .unwrap();
    });
    work.keys("cmd-s");
    assert_eq!(fs::read_to_string(path).unwrap().trim(), SCRIPTS);
    work.read(|view, _| assert_eq!(names(view), ["Scripts"]));
}

#[gpui::test]
fn a_rescan_reloads_the_registry(cx: &mut TestAppContext) {
    let project = tempfile::tempdir().unwrap();
    let owner = open_project(project.path(), cx);
    cx.run_until_parked();
    write(project.path(), SCRIPTS);
    owner.update(cx, |view, cx| {
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            tree.handle_watch_event(Ok(ProjectEvent::Rescan), cx);
        });
    });
    cx.run_until_parked();
    owner.read_with(cx, |view, _| assert_eq!(names(view), ["Scripts"]));
}

#[gpui::test]
fn a_structural_error_keeps_built_ins_only(cx: &mut TestAppContext) {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), r#"{"scopes":false}"#);
    let owner = open_project(project.path(), cx);
    cx.run_until_parked();
    owner.read_with(cx, |view, _| {
        assert!(
            view.scopes
                .file_error
                .as_deref()
                .unwrap()
                .contains("Expected an array")
        );
        assert!(names(view).is_empty());
        assert!(matches!(
            view.scope_membership(&ScopeRef::BuiltIn(BuiltIn::ProjectFiles)),
            Ok(Membership::All)
        ));
        assert!(matches!(
            view.scope_membership(&ScopeRef::User("Source".into())),
            Err(Unavailable::Missing(_))
        ));
    });
}

#[gpui::test]
fn a_project_switch_drops_the_old_scopes(cx: &mut TestAppContext) {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    write(first.path(), TWO_SCOPES);
    write(second.path(), SCRIPTS);
    let owner = open_project(first.path(), cx);
    cx.run_until_parked();
    owner.update(cx, |view, cx| {
        assert_eq!(names(view), ["Source", "Notes"]);
        view.load_scopes(cx);
        view.open_project(second.path().to_owned(), cx);
        assert!(names(view).is_empty());
    });
    cx.run_until_parked();
    owner.read_with(cx, |view, _| assert_eq!(names(view), ["Scripts"]));
}

#[gpui::test]
fn open_and_current_file_sets_are_project_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("real");
    let link = temp.path().join("link");
    fs::create_dir(&root).unwrap();
    symlink(&root, &link).unwrap();
    fs::write(root.join("a.txt"), "a").unwrap();
    fs::write(root.join("b.txt"), "b").unwrap();
    let outside = temp.path().join("outside.txt");
    fs::write(&outside, "outside").unwrap();
    let owner = open_project(&link, cx);
    for path in [outside, link.join("a.txt"), link.join("b.txt")] {
        owner.update(cx, |view, cx| view.open_document(path, cx));
        cx.run_until_parked();
    }
    owner.read_with(cx, |view, _| {
        let paths = |built_in| match view.scope_membership(&ScopeRef::BuiltIn(built_in)).unwrap() {
            Membership::Paths(paths) => paths,
            _ => panic!("expected a path set"),
        };
        assert_eq!(
            *paths(BuiltIn::OpenFiles),
            ["a.txt".into(), "b.txt".into()].into()
        );
        assert_eq!(*paths(BuiltIn::CurrentFile), ["b.txt".into()].into());
    });
}

#[gpui::test]
fn changed_files_reuses_membership_until_the_git_status_generation_changes(
    cx: &mut TestAppContext,
) {
    let project = tempfile::tempdir().unwrap();
    let owner = open_project(project.path(), cx);
    cx.run_until_parked();
    owner.update(cx, |view, _| {
        let changed = |view: &Foundation| match view
            .scope_membership(&ScopeRef::BuiltIn(BuiltIn::ChangedFiles))
            .unwrap()
        {
            Membership::Paths(paths) => paths,
            _ => panic!("expected a path set"),
        };
        let ready = |path: &str| Ready {
            worktree: project.path().canonicalize().unwrap(),
            head: Head {
                branch: None,
                oid: None,
            },
            entries: vec![Entry::Untracked { path: path.into() }],
            sequence: Sequence::None,
        };
        assert!(view.apply_git_snapshot(Ok(ready("first.ts"))));
        let first = changed(view);
        assert!(Arc::ptr_eq(&first, &changed(view)));
        assert!(view.apply_git_snapshot(Ok(ready("second.ts"))));
        assert_eq!(*changed(view), ["second.ts".into()].into());
    });
}

#[gpui::test]
fn changed_files_includes_paths_inside_a_decomposed_project_root(cx: &mut TestAppContext) {
    use unicode_normalization::UnicodeNormalization;

    let worktree = tempfile::tempdir().unwrap();
    let folder: String = "tài-liệu".nfd().collect();
    let root = worktree.path().join(folder);
    fs::create_dir(&root).unwrap();
    fs::write(root.join("file.md"), "changed").unwrap();
    let owner = open_project(&root, cx);
    cx.run_until_parked();
    owner.update(cx, |view, _| {
        assert!(view.apply_git_snapshot(Ok(Ready {
            worktree: worktree.path().canonicalize().unwrap(),
            head: Head {
                branch: None,
                oid: None,
            },
            entries: vec![Entry::Untracked {
                path: "tài-liệu/file.md".into(),
            }],
            sequence: Sequence::None,
        })));
        let Membership::Paths(paths) = view
            .scope_membership(&ScopeRef::BuiltIn(BuiltIn::ChangedFiles))
            .unwrap()
        else {
            panic!("expected a path set");
        };
        assert_eq!(*paths, ["file.md".into()].into());
    });
}

#[test]
fn scope_changes_report_removed_and_edited_names_even_when_an_edit_renames_a_scope() {
    let project = tempfile::tempdir().unwrap();
    write(project.path(), TWO_SCOPES);
    let before = Registry::from(ScopeFile::load(project.path()));
    write(
        project.path(),
        r#"{"scopes":[{"name":"Renamed","pattern":"lib/**"},{"name":"New","pattern":"**"}]}"#,
    );
    let after = Registry::from(ScopeFile::load(project.path()));
    let renames = [("Source".into(), "Renamed".into())];
    assert_eq!(
        changed_scope_names(&before, &after, &renames),
        [
            "Source".into(),
            "Renamed".into(),
            "Notes".into(),
            "New".into()
        ]
        .into()
    );
    assert!(changed_scope_names(&after, &after, &[]).is_empty());
}
