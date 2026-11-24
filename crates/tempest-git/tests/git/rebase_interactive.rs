use std::{fs, time::Duration};

use tempest_git::{
    GitError, PlanAction, RebasePlan, Repository, Sequence, SequenceOutcome, StopReason,
};

use crate::{
    merge::mergeable,
    rebase_plan::{oid, pick},
    sequence::diverged,
    support::{Fixture, SleepingHook},
};

fn two_steps() -> (Fixture, RebasePlan) {
    let fixture = mergeable(true);
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    let plan = RebasePlan {
        base: oid(&fixture, "HEAD~2"),
        steps: vec![pick(&fixture, "HEAD~1"), pick(&fixture, "HEAD")],
    };
    (fixture, plan)
}

fn conflict_plan() -> (Fixture, RebasePlan) {
    let fixture = diverged();
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    fs::write(fixture.root.join("omit"), "omit\n").unwrap();
    fixture.commit_all("omit");
    let mut plan = RebasePlan {
        base: oid(&fixture, "other"),
        steps: vec![
            pick(&fixture, "HEAD~1"),
            pick(&fixture, "HEAD~2"),
            pick(&fixture, "HEAD"),
        ],
    };
    plan.steps[2].action = PlanAction::Drop;
    (fixture, plan)
}

fn completed(outcome: SequenceOutcome) {
    assert!(
        matches!(outcome, SequenceOutcome::Completed { .. }),
        "{outcome:?}"
    );
}

fn stopped_on_conflict(outcome: SequenceOutcome) {
    assert!(
        matches!(
            outcome,
            SequenceOutcome::Stopped(Sequence::Rebase {
                reason: StopReason::Conflict { .. },
                ..
            })
        ),
        "{outcome:?}"
    );
}

fn reword(message: &str) -> PlanAction {
    PlanAction::Reword {
        message: message.into(),
    }
}

fn resolve(fixture: &Fixture) {
    fs::write(fixture.root.join("f"), "resolved\n").unwrap();
    fixture.git(&["add", "f"]);
}

fn rebase(fixture: &Fixture, plan: &RebasePlan) -> Repository {
    let repo = fixture.open(&fixture.root);
    completed(repo.rebase_interactive(plan, None));
    repo
}

#[test]
fn reorders_commits() {
    let (fixture, mut plan) = two_steps();
    plan.steps.reverse();
    rebase(&fixture, &plan);
    assert_eq!(
        fixture.git(&["log", "-3", "--format=%s"]),
        b"main\nnext\nbase\n"
    );
}

#[test]
fn drops_a_commit() {
    let (fixture, mut plan) = two_steps();
    plan.steps[0].action = PlanAction::Drop;
    rebase(&fixture, &plan);
    assert_eq!(fixture.git(&["log", "-2", "--format=%s"]), b"next\nbase\n");
    assert!(!fixture.root.join("main").exists());
}

#[test]
fn rewords_without_an_editor() {
    let (fixture, mut plan) = two_steps();
    fixture.git(&["config", "core.editor", "false"]);
    fixture.git(&["config", "sequence.editor", "false"]);
    fixture.hook("pre-commit", "exit 1");
    fixture.hook("commit-msg", "exit 1");
    plan.steps[0].action = reword("rewritten\n");
    rebase(&fixture, &plan);
    assert_eq!(
        fixture.git(&["log", "-2", "--format=%s"]),
        b"next\nrewritten\n"
    );
}

#[test]
fn squashes_with_the_supplied_message() {
    let (fixture, mut plan) = two_steps();
    fs::write(fixture.root.join("third"), "third\n").unwrap();
    fixture.commit_all("third");
    let mut third = pick(&fixture, "HEAD");
    third.action = PlanAction::Fixup;
    plan.steps.push(third);
    plan.steps[1].action = PlanAction::Squash {
        message: Some("#combined\n\nnew body\n".into()),
    };
    rebase(&fixture, &plan);
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%B"]),
        b"#combined\n\nnew body\n\n"
    );
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD^"]),
        format!("{}\n", plan.base).as_bytes()
    );
    assert_eq!(fixture.git(&["show", "HEAD:third"]), b"third\n");
}

#[test]
fn squash_without_a_message_keeps_the_combined_one() {
    let (fixture, mut plan) = two_steps();
    plan.steps[1].action = PlanAction::Squash { message: None };
    rebase(&fixture, &plan);
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%B"]),
        b"main\n\nnext\n\n"
    );
}

#[test]
fn fixup_keeps_the_first_message() {
    let (fixture, mut plan) = two_steps();
    plan.steps[1].action = PlanAction::Fixup;
    rebase(&fixture, &plan);
    assert_eq!(fixture.git(&["log", "-2", "--format=%s"]), b"main\nbase\n");
    assert_eq!(fixture.git(&["show", "HEAD:next"]), b"next\n");
}

#[test]
fn stops_on_conflict_then_continues_to_the_planned_history() {
    let (fixture, plan) = conflict_plan();
    let repo = fixture.open(&fixture.root);
    stopped_on_conflict(repo.rebase_interactive(&plan, None));
    resolve(&fixture);
    completed(repo.sequence_continue(None));
    assert_eq!(
        fixture.git(&["log", "-4", "--format=%s"]),
        b"main\nnext\nother\nbase\n"
    );
    assert_eq!(fixture.git(&["show", "HEAD:f"]), b"resolved\n");
    assert!(!fixture.root.join("omit").exists());
    assert!(!fixture.root.join(".git/tempest/rebase").exists());
}

#[test]
fn reword_after_a_conflict_runs_once_the_step_is_resolved() {
    let (fixture, mut plan) = conflict_plan();
    plan.steps[1].action = reword("rewritten after resolution\n");
    let repo = fixture.open(&fixture.root);
    stopped_on_conflict(repo.rebase_interactive(&plan, None));
    resolve(&fixture);
    completed(repo.sequence_continue(None));
    assert_eq!(
        fixture.git(&["log", "-2", "--format=%s"]),
        b"rewritten after resolution\nnext\n"
    );
}

fn assert_abort_restores(
    fixture: &Fixture,
    repo: &Repository,
    head: &[u8],
    index: &[u8],
    bytes: &[u8],
) {
    repo.sequence_abort().unwrap();
    assert_eq!(fixture.git(&["symbolic-ref", "HEAD"]), b"refs/heads/main\n");
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD", "main"]),
        [head, head].concat()
    );
    assert_eq!(fixture.git(&["ls-files", "--stage"]), index);
    assert_eq!(fs::read(fixture.root.join("f")).unwrap(), bytes);
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert!(!fixture.root.join(".git/tempest/rebase").exists());
}

#[test]
fn abort_restores_the_branch_ref_head_index_and_worktree() {
    let (fixture, plan) = conflict_plan();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let index = fixture.git(&["ls-files", "--stage"]);
    let bytes = fs::read(fixture.root.join("f")).unwrap();
    let repo = fixture.open(&fixture.root);
    stopped_on_conflict(repo.rebase_interactive(&plan, None));
    assert_abort_restores(&fixture, &repo, &head, &index, &bytes);
}

#[test]
fn rebase_refuses_to_overwrite_an_ignored_file_from_the_target() {
    for interactive in [true, false] {
        let fixture = diverged();
        fixture.git(&["switch", "other"]);
        let file = fixture.root.join("ignored");
        fs::write(&file, "upstream\n").unwrap();
        fixture.commit_all("track ignored path upstream");
        fixture.git(&["switch", "main"]);
        fs::write(fixture.root.join(".git/info/exclude"), "/ignored\n").unwrap();
        fs::write(&file, "local bytes\n").unwrap();
        let repo = fixture.open(&fixture.root);
        let result = if interactive {
            repo.rebase_interactive(
                &RebasePlan {
                    base: oid(&fixture, "other"),
                    steps: vec![pick(&fixture, "HEAD")],
                },
                None,
            )
        } else {
            repo.rebase("HEAD^", Some("other"), None)
        };
        if matches!(&result, SequenceOutcome::Stopped(_)) {
            repo.sequence_abort().unwrap();
        }
        assert_eq!(
            fs::read(&file).ok().as_deref(),
            Some(b"local bytes\n".as_slice()),
            "{result:?}"
        );
        assert!(
            matches!(result, SequenceOutcome::Failed(GitError::IgnoredCheckout { ref path }) if path == std::path::Path::new("ignored")),
            "{result:?}"
        );
        assert_eq!(repo.sequence().unwrap(), Sequence::None);
        assert_eq!(fixture.git(&["symbolic-ref", "HEAD"]), b"refs/heads/main\n");
    }
}

#[test]
fn works_in_a_repository_path_with_spaces_and_quotes() {
    let (mut fixture, mut plan) = two_steps();
    let renamed = fixture.root.with_file_name("a repo with 'quotes'");
    fs::rename(&fixture.root, &renamed).unwrap();
    fixture.root = renamed;
    plan.steps[1].action = reword("rewritten\n");
    rebase(&fixture, &plan);
    assert_eq!(fixture.git(&["log", "-1", "--format=%s"]), b"rewritten\n");
}

#[test]
fn removes_its_scratch_files_after_completion_and_abort() {
    let (fixture, mut plan) = two_steps();
    plan.steps[0].action = reword("rewritten\n");
    rebase(&fixture, &plan);
    assert!(!fixture.root.join(".git/tempest/rebase").exists());
    let (fixture, mut plan) = conflict_plan();
    plan.steps[1].action = reword("rewritten\n");
    let repo = fixture.open(&fixture.root);
    stopped_on_conflict(repo.rebase_interactive(&plan, None));
    assert!(fixture.root.join(".git/tempest/rebase").is_dir());
    repo.sequence_abort().unwrap();
    assert!(!fixture.root.join(".git/tempest/rebase").exists());
}

#[test]
fn continue_after_a_failed_reword_retries_it() {
    let (fixture, mut plan) = two_steps();
    plan.steps[0].action = reword("rewritten\n");
    fixture.hook("prepare-commit-msg", "if grep -qx rewritten \"$1\" && test ! -e .git/failed-amend; then touch .git/failed-amend; exit 1; fi");
    let repo = fixture.open(&fixture.root);
    let outcome = repo.rebase_interactive(&plan, None);
    assert!(
        matches!(outcome, SequenceOutcome::Stopped(Sequence::Rebase {
        reason: StopReason::ExecFailed { ref command }, ..
    }) if command.starts_with("git commit --amend")),
        "{outcome:?}"
    );
    assert!(fixture.root.join(".git/failed-amend").exists());
    completed(repo.sequence_continue(None));
    assert_eq!(
        fixture.git(&["log", "-2", "--format=%s"]),
        b"next\nrewritten\n"
    );
}

#[test]
fn rewords_a_message_whose_lines_start_with_a_hash() {
    let (fixture, mut plan) = two_steps();
    plan.steps[1].action = reword("#123 fix crash\n# another line\n");
    rebase(&fixture, &plan);
    assert_eq!(
        fixture.git(&["log", "-1", "--format=%B"]),
        b"#123 fix crash\n# another line\n\n"
    );
}

#[test]
fn timeout_mid_plan_leaves_an_abortable_rebase() {
    let fixture = diverged();
    let head = fixture.git(&["rev-parse", "HEAD"]);
    let index = fixture.git(&["ls-files", "--stage"]);
    let bytes = fs::read(fixture.root.join("f")).unwrap();
    let mut plan = RebasePlan {
        base: oid(&fixture, "HEAD^"),
        steps: vec![pick(&fixture, "HEAD")],
    };
    plan.steps[0].action = reword("rewritten\n");
    let hook = SleepingHook::install(
        &fixture,
        "post-commit",
        "test \"$(git log -1 --format=%s)\" = rewritten || exit 0",
    );
    let repo = fixture.open(&fixture.root);
    let outcome = repo.rebase_interactive(&plan, Some(Duration::from_secs(3)));
    hook.assert_gone();
    assert!(
        matches!(
            outcome,
            SequenceOutcome::Stopped(Sequence::Rebase {
                reason: StopReason::Other,
                ..
            })
        ),
        "{outcome:?}"
    );
    assert_abort_restores(&fixture, &repo, &head, &index, &bytes);
}

#[test]
fn timeout_before_an_interactive_rebase_kills_the_hook_and_cleans_scratch() {
    let (fixture, mut plan) = conflict_plan();
    plan.steps[1].action = reword("rewritten\n");
    let hook = SleepingHook::install(&fixture, "pre-rebase", "");
    let repo = fixture.open(&fixture.root);
    let outcome = repo.rebase_interactive(&plan, Some(Duration::from_secs(3)));
    hook.assert_gone();
    assert!(
        matches!(outcome, SequenceOutcome::Failed(GitError::TimedOut)),
        "{outcome:?}"
    );
    assert_eq!(repo.sequence().unwrap(), Sequence::None);
    assert!(!fixture.root.join(".git/tempest/rebase").exists());
}

#[test]
fn abort_reports_and_preserves_an_existing_index_lock() {
    let (fixture, plan) = conflict_plan();
    let repo = fixture.open(&fixture.root);
    stopped_on_conflict(repo.rebase_interactive(&plan, None));
    let lock = fixture.root.join(".git/index.lock");
    fs::write(&lock, b"external lock").unwrap();
    assert!(matches!(repo.sequence_abort(), Err(GitError::Locked { path }) if path == lock));
    assert_eq!(fs::read(&lock).unwrap(), b"external lock");
    fs::remove_file(&lock).unwrap();
    repo.sequence_abort().unwrap();
}
