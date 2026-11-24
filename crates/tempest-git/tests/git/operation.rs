use std::{fs, path::Path};

use tempest_git::{
    ApplyOutcome, Availability, LogQuery, LogRefs, OperationContext, OperationId, OperationOutcome,
    OperationRequest, Selection, available, execute, operations,
};

use crate::support::Fixture;

fn enabled(context: &OperationContext) -> Vec<OperationId> {
    operations()
        .iter()
        .map(|entry| entry.id)
        .filter(|id| available(*id, context) == Availability::Available)
        .collect()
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
    assert_eq!(enabled(&context), [OperationId::Stage]);
    assert!(!f.marker.exists());
    repo.stage(&[Path::new("file")]).unwrap();
    let context = repo.operation_context(None).unwrap();
    assert_eq!(
        enabled(&context),
        [OperationId::Commit, OperationId::Unstage]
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
    assert_eq!(repo.stash_list().unwrap(), [entry.clone()]);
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
