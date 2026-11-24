use std::{fs, path::Path};

use tempest_git::{
    ApplyOutcome, Availability, LogQuery, LogRefs, MergeMode, OperationContext, OperationId,
    OperationOutcome, OperationRequest, ParkSelection, Selection, Sequence, SequenceOutcome,
    available, execute, operations,
};

use crate::{sequence::diverged, support::Fixture};

fn enabled(context: &OperationContext) -> Vec<OperationId> {
    operations()
        .iter()
        .map(|entry| entry.id)
        .filter(|id| available(*id, context) == Availability::Available)
        .collect()
}

#[test]
fn operation_context_keeps_status_branches_and_stashes_when_sequence_is_unreadable() {
    let f = diverged();
    fs::write(f.root.join("f"), "stashed\n").unwrap();
    f.git(&["stash", "push", "-m", "unrelated stash"]);
    let repo = f.open(&f.root);
    let started = repo.rebase("other", None, None);
    assert!(
        matches!(started, SequenceOutcome::Stopped(_)),
        "{started:?}"
    );
    let readable = repo.operation_context(None).unwrap();
    let todo = f.root.join(".git/rebase-merge/git-rebase-todo");
    fs::remove_file(&todo).unwrap();
    fs::create_dir(&todo).unwrap();
    assert!(repo.sequence().is_err());
    let snapshot = repo.operation_context(None).unwrap();
    assert_eq!(snapshot.sequence, Sequence::Unreadable);
    assert_eq!(snapshot.status, readable.status);
    assert_eq!(snapshot.branches, readable.branches);
    assert_eq!(snapshot.stashes, readable.stashes);
    let available = enabled(&snapshot);
    assert!(available.contains(&OperationId::Log));
    assert!(available.contains(&OperationId::StashApply));
    assert!(!available.contains(&OperationId::Rebase));
    assert!(!available.contains(&OperationId::SequenceAbort));
}

#[test]
fn operation_availability_uses_only_the_snapshot_on_an_unborn_branch() {
    let f = Fixture::new();
    let repo = f.open(&f.root);
    fs::write(f.root.join("file"), "new file").unwrap();
    let context = repo
        .operation_context(Some(Selection {
            path: "file".into(),
            is_dir: false,
            lines: Some((1, 1)),
        }))
        .unwrap();
    fs::remove_file(&f.marker).unwrap();
    assert_eq!(
        enabled(&context),
        [
            OperationId::Stage,
            OperationId::ParkRestore,
            OperationId::ParkDrop,
            OperationId::ParkImport,
        ]
    );
    assert!(!f.marker.exists());
    repo.stage(&[Path::new("file")]).unwrap();
    let context = repo.operation_context(None).unwrap();
    assert_eq!(
        enabled(&context),
        [
            OperationId::Commit,
            OperationId::Unstage,
            OperationId::ParkRestore,
            OperationId::ParkDrop,
            OperationId::ParkImport,
        ]
    );
}

#[test]
fn operation_context_enables_branch_stash_and_selection_operations() {
    let f = Fixture::new();
    fs::create_dir(f.root.join("folder")).unwrap();
    fs::write(f.root.join("folder/file"), "base\n").unwrap();
    f.commit_all("base");
    f.git(&["branch", "other"]);
    let repo = f.open(&f.root);
    fs::write(f.root.join("folder/file"), "stash\n").unwrap();
    repo.stash_save("stash", false).unwrap().unwrap();
    let context = repo
        .operation_context(Some(Selection {
            path: "folder/file".into(),
            is_dir: false,
            lines: None,
        }))
        .unwrap();
    assert_eq!(
        enabled(&context),
        [
            OperationId::SwitchBranch,
            OperationId::StashApply,
            OperationId::StashPop,
            OperationId::StashDrop,
            OperationId::Merge,
            OperationId::Rebase,
            OperationId::RebaseInteractive,
            OperationId::CherryPick,
            OperationId::ParkRestore,
            OperationId::ParkDrop,
            OperationId::ParkImport,
            OperationId::Log,
            OperationId::FileHistory,
            OperationId::Blame,
        ]
    );
    let context = repo
        .operation_context(Some(Selection {
            path: "folder".into(),
            is_dir: true,
            lines: None,
        }))
        .unwrap();
    assert_eq!(
        available(OperationId::FolderHistory, &context),
        Availability::Available
    );
    assert!(matches!(
        available(OperationId::FileHistory, &context),
        Availability::Unavailable(_)
    ));
    let context = repo
        .operation_context(Some(Selection {
            path: "folder/file".into(),
            is_dir: false,
            lines: Some((1, 1)),
        }))
        .unwrap();
    assert_eq!(
        available(OperationId::RangeHistory, &context),
        Availability::Available
    );
}

#[test]
fn operation_commit_availability_rejects_conflicts_even_with_staged_changes() {
    let f = Fixture::new();
    fs::write(f.root.join("file"), "base\n").unwrap();
    f.commit_all("base");
    f.git(&["switch", "-c", "other"]);
    fs::write(f.root.join("file"), "other\n").unwrap();
    f.commit_all("other");
    f.git(&["switch", "main"]);
    fs::write(f.root.join("file"), "main\n").unwrap();
    f.commit_all("main");
    assert!(!f.git_output(&["merge", "other"]).status.success());
    let repo = f.open(&f.root);
    fs::write(f.root.join("staged"), "ready\n").unwrap();
    repo.stage(&[Path::new("staged")]).unwrap();
    let context = repo.operation_context(None).unwrap();
    assert!(
        matches!(available(OperationId::Commit, &context), Availability::Unavailable(reason) if reason.contains("conflicts"))
    );
}

#[test]
fn operation_execute_returns_the_same_results_as_the_direct_reads() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    let query = LogQuery {
        refs: LogRefs::Head,
        limit: 10,
    };
    assert_eq!(
        execute(&repo, OperationRequest::Log(query.clone())).unwrap(),
        OperationOutcome::Log(repo.log(&query).unwrap())
    );
    assert_eq!(
        execute(
            &repo,
            OperationRequest::FileHistory {
                path: path.into(),
                skip: 0,
                limit: 10
            }
        )
        .unwrap(),
        OperationOutcome::FileHistory(repo.file_history(path, 0, 10).unwrap())
    );
}

#[test]
fn operation_execute_commit_and_stash_requests_change_the_repository() {
    let f = Fixture::new();
    let path = Path::new("file");
    fs::write(f.root.join(path), "base\n").unwrap();
    f.commit_all("base");
    let parent = f.git(&["rev-parse", "HEAD"]);
    let repo = f.open(&f.root);
    fs::write(f.root.join(path), "committed\n").unwrap();
    assert_eq!(
        execute(
            &repo,
            OperationRequest::Stage {
                paths: vec![path.into()]
            }
        )
        .unwrap(),
        OperationOutcome::Stage
    );
    assert_eq!(
        execute(
            &repo,
            OperationRequest::Commit {
                message: "via execute".into()
            }
        )
        .unwrap(),
        OperationOutcome::Commit
    );
    assert_eq!(
        f.git(&["show", "-s", "--format=%s", "HEAD"]),
        b"via execute\n"
    );
    assert_eq!(f.git(&["rev-parse", "HEAD^"]), parent);
    assert!(repo.stash_list().unwrap().is_empty());
    fs::write(f.root.join(path), "stashed\n").unwrap();
    let outcome = execute(
        &repo,
        OperationRequest::StashSave {
            message: "via execute".into(),
            include_untracked: false,
        },
    )
    .unwrap();
    let OperationOutcome::StashSave(Some(entry)) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(repo.stash_list().unwrap(), std::slice::from_ref(&entry));
    assert_eq!(fs::read(f.root.join(path)).unwrap(), b"committed\n");
    let outcome = execute(&repo, OperationRequest::StashPop { oid: entry.oid }).unwrap();
    let OperationOutcome::StashPop(result) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(result.apply, ApplyOutcome::Clean);
    assert!(result.dropped);
    assert!(repo.stash_list().unwrap().is_empty());
    assert_eq!(fs::read(f.root.join(path)).unwrap(), b"stashed\n");
}

#[test]
fn operation_execute_runs_branch_unstage_stash_history_and_blame_requests() {
    use std::path::PathBuf;

    use tempest_git::{BlameOptions, Entry};

    let f = Fixture::new();
    fs::create_dir(f.root.join("folder")).unwrap();
    let path = PathBuf::from("folder/file");
    fs::write(f.root.join(&path), "one\ntwo\n").unwrap();
    f.commit_all("base");
    fs::write(f.root.join(&path), "one\nchanged\n").unwrap();
    f.commit_all("second");
    f.git(&["branch", "other", "HEAD~1"]);
    let repo = f.open(&f.root);

    let range = execute(
        &repo,
        OperationRequest::RangeHistory {
            path: path.clone(),
            start_line: 2,
            end_line: 2,
            skip: 0,
            limit: 10,
        },
    )
    .unwrap();
    assert_eq!(
        range,
        OperationOutcome::RangeHistory(repo.range_history(&path, 2, 2, 0, 10).unwrap())
    );
    let OperationOutcome::RangeHistory(history) = range else {
        unreachable!()
    };
    assert_eq!(
        history
            .entries
            .iter()
            .map(|entry| entry.commit.subject.as_str())
            .collect::<Vec<_>>(),
        ["second", "base"]
    );
    let folder = execute(
        &repo,
        OperationRequest::FolderHistory {
            path: "folder".into(),
            skip: 0,
            limit: 10,
        },
    )
    .unwrap();
    assert_eq!(
        folder,
        OperationOutcome::FolderHistory(repo.folder_history(Path::new("folder"), 0, 10).unwrap())
    );
    let blame = execute(
        &repo,
        OperationRequest::Blame {
            path: path.clone(),
            options: BlameOptions::default(),
        },
    )
    .unwrap();
    let OperationOutcome::Blame(blame) = blame else {
        panic!("{blame:?}")
    };
    assert_eq!(blame, repo.blame(&path, &BlameOptions::default()).unwrap());
    assert_eq!(blame.commits[blame.lines[1].commit].summary, "second");

    fs::write(f.root.join(&path), "staged\n").unwrap();
    repo.stage(&[path.as_path()]).unwrap();
    assert_eq!(
        execute(
            &repo,
            OperationRequest::Unstage {
                paths: vec![path.clone()]
            }
        )
        .unwrap(),
        OperationOutcome::Unstage
    );
    assert!(repo.status().unwrap().entries.iter().all(|entry| matches!(
        entry,
        Entry::Tracked { index, .. } if *index == tempest_git::Change::Unmodified
    )));
    let OperationOutcome::StashSave(Some(stash)) = execute(
        &repo,
        OperationRequest::StashSave {
            message: "kept".into(),
            include_untracked: false,
        },
    )
    .unwrap() else {
        panic!("nothing stashed")
    };
    assert_eq!(
        execute(
            &repo,
            OperationRequest::StashApply {
                oid: stash.oid.clone()
            }
        )
        .unwrap(),
        OperationOutcome::StashApply(ApplyOutcome::Clean)
    );
    assert_eq!(fs::read(f.root.join(&path)).unwrap(), b"staged\n");
    assert_eq!(repo.stash_list().unwrap(), std::slice::from_ref(&stash));
    assert_eq!(
        execute(&repo, OperationRequest::StashDrop { oid: stash.oid }).unwrap(),
        OperationOutcome::StashDrop
    );
    assert!(repo.stash_list().unwrap().is_empty());

    f.git(&["checkout", "--", "."]);
    assert_eq!(
        execute(
            &repo,
            OperationRequest::SwitchBranch {
                name: "other".into()
            }
        )
        .unwrap(),
        OperationOutcome::SwitchBranch
    );
    assert_eq!(repo.status().unwrap().head.branch.as_deref(), Some("other"));
    assert_eq!(fs::read(f.root.join(&path)).unwrap(), b"one\ntwo\n");
}

#[test]
fn operation_selection_operations_need_a_tracked_selection_and_stash_needs_changes() {
    let f = Fixture::new();
    fs::write(f.root.join("tracked"), "base\n").unwrap();
    f.commit_all("base");
    fs::write(f.root.join("new"), "untracked\n").unwrap();
    let repo = f.open(&f.root);
    let context = repo
        .operation_context(Some(Selection {
            path: "new".into(),
            is_dir: false,
            lines: Some((1, 1)),
        }))
        .unwrap();
    for id in [
        OperationId::FileHistory,
        OperationId::Blame,
        OperationId::RangeHistory,
        OperationId::FolderHistory,
    ] {
        assert!(
            matches!(available(id, &context), Availability::Unavailable(_)),
            "{id:?}"
        );
    }
    assert_eq!(
        available(OperationId::StashSave, &context),
        Availability::Available
    );
    fs::remove_file(f.root.join("new")).unwrap();
    let clean = repo.operation_context(None).unwrap();
    for id in [
        OperationId::StashSave,
        OperationId::Stage,
        OperationId::Commit,
        OperationId::StashPop,
    ] {
        assert!(
            matches!(available(id, &clean), Availability::Unavailable(_)),
            "{id:?}"
        );
    }
}

#[test]
fn operation_stage_is_available_to_mark_a_conflict_resolved() {
    use tempest_git::Entry;

    let f = Fixture::new();
    fs::write(f.root.join("file"), "base\n").unwrap();
    f.commit_all("base");
    f.git(&["switch", "-c", "other"]);
    fs::write(f.root.join("file"), "other\n").unwrap();
    f.commit_all("other");
    f.git(&["switch", "main"]);
    fs::write(f.root.join("file"), "main\n").unwrap();
    f.commit_all("main");
    assert!(!f.git_output(&["merge", "other"]).status.success());
    fs::write(f.root.join("file"), "resolved\n").unwrap();
    let repo = f.open(&f.root);
    let context = repo.operation_context(None).unwrap();
    assert!(
        matches!(context.status.entries.as_slice(), [Entry::Conflicted { path, .. }] if path == Path::new("file"))
    );
    let availability = available(OperationId::Stage, &context);
    assert_eq!(
        execute(
            &repo,
            OperationRequest::Stage {
                paths: vec!["file".into()]
            }
        )
        .unwrap(),
        OperationOutcome::Stage
    );
    assert!(
        repo.status()
            .unwrap()
            .entries
            .iter()
            .all(|entry| !matches!(entry, Entry::Conflicted { .. }))
    );
    assert_eq!(availability, Availability::Available);
}

#[test]
fn operation_can_commit_a_merge_with_no_staged_changes() {
    let f = Fixture::new();
    let file = f.root.join("file");
    fs::write(&file, "base\n").unwrap();
    f.commit_all("base");
    f.git(&["switch", "-c", "side"]);
    fs::write(&file, "agreed\n").unwrap();
    f.commit_all("side agrees");
    f.git(&["switch", "main"]);
    fs::write(&file, "agreed\n").unwrap();
    f.commit_all("main agrees");
    f.git(&["merge", "--no-ff", "--no-commit", "side"]);

    let repo = f.open(&f.root);
    let context = repo.operation_context(None).unwrap();
    assert!(context.status.entries.is_empty());
    assert_eq!(
        available(OperationId::Unstage, &context),
        Availability::Unavailable("No staged changes")
    );
    let availability = available(OperationId::Commit, &context);
    assert_eq!(
        execute(
            &repo,
            OperationRequest::Commit {
                message: "record the merge".into()
            }
        )
        .unwrap(),
        OperationOutcome::Commit
    );
    let parents = f.git(&["show", "-s", "--format=%P", "HEAD"]);
    assert_eq!(
        String::from_utf8(parents)
            .unwrap()
            .split_whitespace()
            .count(),
        2
    );
    assert_eq!(availability, Availability::Available);
    assert_eq!(
        available(OperationId::Commit, &repo.operation_context(None).unwrap()),
        Availability::Unavailable("No staged changes")
    );
}

#[test]
fn ignored_file_history_and_blame_return_normal_results() {
    let f = Fixture::new();
    fs::write(f.root.join(".gitignore"), "ignored\n").unwrap();
    f.commit_all("ignore file");
    let path = Path::new("ignored");
    fs::write(f.root.join(path), "ignored contents\n").unwrap();
    let repo = f.open(&f.root);
    let context = repo
        .operation_context(Some(Selection {
            path: path.into(),
            is_dir: false,
            lines: None,
        }))
        .unwrap();
    assert_eq!(
        available(OperationId::FileHistory, &context),
        Availability::Available
    );
    assert_eq!(
        available(OperationId::Blame, &context),
        Availability::Available
    );
    assert_eq!(repo.file_history(path, 0, 10).unwrap(), []);
    assert!(matches!(
        repo.blame(path, &Default::default()),
        Err(tempest_git::GitError::Failed { .. })
    ));
}

#[test]
fn sequence_operations_follow_the_snapshot() {
    let f = Fixture::new();
    fs::write(f.root.join("f"), "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    let mut context = repo.operation_context(None).unwrap();
    fs::remove_file(&f.marker).unwrap();
    for (sequence, enabled) in [
        (Sequence::None, [false, false, false]),
        (Sequence::Am, [false, false, false]),
        (
            Sequence::Merge {
                head: "side".into(),
            },
            [true, true, false],
        ),
        (Sequence::CherryPick { head: None }, [true, true, true]),
        (Sequence::Revert { head: None }, [true, true, true]),
    ] {
        context.sequence = sequence;
        for (id, expected) in [
            OperationId::SequenceContinue,
            OperationId::SequenceAbort,
            OperationId::SequenceSkip,
        ]
        .into_iter()
        .zip(enabled)
        {
            assert_eq!(
                available(id, &context) == Availability::Available,
                expected,
                "{id:?} in {:?}",
                context.sequence
            );
        }
    }
    assert!(!f.marker.exists());
}

#[test]
fn start_operations_are_unavailable_during_a_sequence() {
    let f = Fixture::new();
    let file = f.root.join("f");
    fs::write(&file, "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    let mut context = repo.operation_context(None).unwrap();
    let start = [
        OperationId::Merge,
        OperationId::Rebase,
        OperationId::RebaseInteractive,
        OperationId::CherryPick,
    ];
    for id in start {
        assert_eq!(available(id, &context), Availability::Available);
    }
    for sequence in [Sequence::CherryPick { head: None }, Sequence::Am] {
        context.sequence = sequence;
        for id in start {
            assert!(
                matches!(available(id, &context), Availability::Unavailable(_)),
                "{id:?} in {:?}",
                context.sequence
            );
        }
    }
}

#[test]
fn executes_a_merge_request_end_to_end() {
    let f = Fixture::new();
    let file = f.root.join("f");
    fs::write(&file, "base\n").unwrap();
    f.commit_all("base");
    f.git(&["switch", "-c", "side"]);
    fs::write(&file, "side\n").unwrap();
    f.commit_all("side");
    f.git(&["switch", "main"]);
    let repo = f.open(&f.root);
    let side = String::from_utf8(f.git(&["rev-parse", "side"])).unwrap();
    assert_eq!(
        execute(
            &repo,
            OperationRequest::Merge {
                revision: "side".into(),
                mode: MergeMode::FastForwardOnly
            }
        )
        .unwrap(),
        OperationOutcome::SequenceCompleted {
            head: side.trim().into()
        }
    );
    assert_eq!(
        repo.status().unwrap().head.oid.as_deref(),
        Some(side.trim())
    );
    assert_eq!(fs::read(&file).unwrap(), b"side\n");
}

#[test]
fn executes_park_requests_using_the_supplied_store() {
    let f = Fixture::new();
    let file = f.root.join("f");
    fs::write(&file, "base\n").unwrap();
    f.commit_all("base");
    let repo = f.open(&f.root);
    let app_support = f.settings.join("app-support");
    fs::write(&file, "parked\n").unwrap();
    let OperationOutcome::ParkSaved(entry) = execute(
        &repo,
        OperationRequest::ParkSave {
            app_support: app_support.clone(),
            name: "entry".into(),
            selection: ParkSelection::Paths(vec!["f".into()]),
        },
    )
    .unwrap() else {
        panic!("expected a parked entry");
    };
    assert_eq!(fs::read(&file).unwrap(), b"base\n");
    assert_eq!(
        execute(
            &repo,
            OperationRequest::ParkRestore {
                app_support: app_support.clone(),
                id: entry.id.clone(),
                remove_when_clean: false,
            }
        )
        .unwrap(),
        OperationOutcome::ParkRestored
    );
    assert_eq!(fs::read(&file).unwrap(), b"parked\n");
    assert_eq!(
        execute(
            &repo,
            OperationRequest::ParkDrop {
                app_support: app_support.clone(),
                id: entry.id,
            }
        )
        .unwrap(),
        OperationOutcome::ParkDropped
    );
    let OperationOutcome::ParkImported(entry) = execute(
        &repo,
        OperationRequest::ParkImport {
            app_support,
            name: "import".into(),
            patch: b"--- a/f\n+++ b/f\n@@ -1 +1 @@\n-parked\n+imported\n".to_vec(),
        },
    )
    .unwrap() else {
        panic!("expected an imported entry");
    };
    assert_eq!(entry.name, "import");
    assert_eq!(fs::read(&file).unwrap(), b"parked\n");
}
