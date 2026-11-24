use std::fs;

use tempest_git::{PlanAction, PlanError, PlanStep, RebasePlan};

use crate::{merge::mergeable, sequence::diverged, support::Fixture};

pub(super) fn oid(fixture: &Fixture, revision: &str) -> String {
    String::from_utf8(fixture.git(&["rev-parse", revision]))
        .unwrap()
        .trim_end()
        .to_owned()
}

pub(super) fn pick(fixture: &Fixture, revision: &str) -> PlanStep {
    PlanStep {
        commit: oid(fixture, revision),
        action: PlanAction::Pick,
    }
}

fn plan_fixture() -> (Fixture, RebasePlan) {
    let fixture = mergeable(true);
    fs::write(fixture.root.join("next"), "next\n").unwrap();
    fixture.commit_all("next");
    let plan = RebasePlan {
        base: oid(&fixture, "HEAD~2"),
        steps: vec![pick(&fixture, "HEAD~1"), pick(&fixture, "HEAD")],
    };
    (fixture, plan)
}

#[test]
fn accepts_a_plan_that_covers_every_commit() {
    let (fixture, mut plan) = plan_fixture();
    plan.steps.reverse();
    fixture
        .open(&fixture.root)
        .validate_rebase_plan(&plan)
        .unwrap();
}

#[test]
fn rejects_a_missing_commit() {
    let (fixture, mut plan) = plan_fixture();
    let step = plan.steps.pop().unwrap();
    assert!(matches!(
        fixture.open(&fixture.root).validate_rebase_plan(&plan),
        Err(PlanError::MissingCommit(oid)) if oid == step.commit
    ));
}

#[test]
fn rejects_an_unknown_commit() {
    let (fixture, mut plan) = plan_fixture();
    let unrelated = pick(&fixture, "other");
    plan.steps.push(unrelated.clone());
    assert!(matches!(
        fixture.open(&fixture.root).validate_rebase_plan(&plan),
        Err(PlanError::UnknownCommit(oid)) if oid == unrelated.commit
    ));
}

#[test]
fn rejects_a_duplicate_commit() {
    let (fixture, mut plan) = plan_fixture();
    plan.steps.push(plan.steps[0].clone());
    assert!(matches!(
        fixture.open(&fixture.root).validate_rebase_plan(&plan),
        Err(PlanError::DuplicateCommit(oid)) if oid == plan.steps[0].commit
    ));
}

#[test]
fn rejects_a_merge_commit() {
    let fixture = mergeable(true);
    fixture.git(&["merge", "--no-edit", "other"]);
    let plan = RebasePlan {
        base: oid(&fixture, "other"),
        steps: vec![pick(&fixture, "HEAD^1"), pick(&fixture, "HEAD")],
    };
    assert!(matches!(
        fixture.open(&fixture.root).validate_rebase_plan(&plan),
        Err(PlanError::MergeCommit(oid)) if oid == plan.steps[1].commit
    ));
}

#[test]
fn rejects_a_leading_squash_or_fixup() {
    let (fixture, mut plan) = plan_fixture();
    plan.steps[0].action = PlanAction::Drop;
    let repo = fixture.open(&fixture.root);
    for action in [PlanAction::Squash { message: None }, PlanAction::Fixup] {
        plan.steps[1].action = action;
        assert!(matches!(
            repo.validate_rebase_plan(&plan),
            Err(PlanError::LeadingSquashOrFixup)
        ));
    }
}

#[test]
fn rejects_a_dirty_worktree() {
    let (fixture, plan) = plan_fixture();
    fs::write(fixture.root.join("base"), "dirty\n").unwrap();
    assert!(matches!(
        fixture.open(&fixture.root).validate_rebase_plan(&plan),
        Err(PlanError::Dirty)
    ));
}

#[test]
fn rejects_a_plan_during_another_sequence() {
    let fixture = diverged();
    let plan = RebasePlan {
        base: oid(&fixture, "HEAD~1"),
        steps: vec![pick(&fixture, "HEAD")],
    };
    assert_eq!(
        fixture.git_output(&["merge", "other"]).status.code(),
        Some(1)
    );
    assert!(matches!(
        fixture.open(&fixture.root).validate_rebase_plan(&plan),
        Err(PlanError::SequenceInProgress)
    ));
}
