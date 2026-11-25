use std::path::{Path, PathBuf};

use tempest_git::{Cancel, PushOptions, RefStatus, Reject, Tags};

use crate::support::{Fixture, RemoteUrl, install_script};

#[test]
fn normal_push_rejects_divergence_but_an_integrated_lease_can_force() {
    let (fixture, bare, _) = seeded();
    let remote = fixture.remote_commit(&bare, "main", "remote", "remote");
    fixture.git(&["fetch", "origin"]);
    fixture.git(&["merge", "--ff-only", "origin/main"]);
    fixture.git(&["commit", "--amend", "-m", "rewritten"]);
    let head = fixture.git_text(&["rev-parse", "HEAD"]);

    let repo = fixture.open(&fixture.root);
    let normal = repo
        .push(&PushOptions::default(), &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_eq!(
        normal.refs[0].status,
        RefStatus::Rejected(Reject::NonFastForward { fetch_first: false }),
    );
    assert_eq!(remote_ref(&fixture, &bare, "refs/heads/main"), remote);
    let forced = repo.push(&lease(), &mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(forced.refs[0].status, RefStatus::Forced);
    assert_eq!(remote_ref(&fixture, &bare, "refs/heads/main"), head);
}

#[test]
fn lease_rejects_when_the_remote_moves_after_fetch() {
    let (fixture, bare, _) = seeded();
    let reviewed = fixture.remote_commit(&bare, "main", "reviewed", "reviewed");
    fixture.git(&["fetch", "origin"]);
    fixture.git(&["merge", "--ff-only", "origin/main"]);
    fixture.git(&["commit", "--amend", "-m", "rewritten"]);
    let remote = fixture.remote_commit(&bare, "main", "unseen", "unseen");
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), reviewed);
    let report = fixture
        .open(&fixture.root)
        .push(&lease(), &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_eq!(
        report.refs[0].status,
        RefStatus::Rejected(Reject::StaleLease)
    );
    assert_eq!(remote_ref(&fixture, &bare, "refs/heads/main"), remote);
}

#[test]
fn lease_without_tracking_expects_an_absent_remote_branch() {
    let (fixture, bare, _) = seeded();
    let remote = fixture.remote_commit(&bare, "main", "remote", "remote");
    fixture.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    fixture.commit_file("local", "local", "local");
    let report = fixture
        .open(&fixture.root)
        .push(&lease(), &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_eq!(
        report.refs[0].status,
        RefStatus::Rejected(Reject::StaleLease)
    );
    assert_eq!(remote_ref(&fixture, &bare, "refs/heads/main"), remote);
}

#[test]
fn fetched_but_unintegrated_tip_prevents_all_push_traffic() {
    let (fixture, bare, _) = seeded();
    let remote = fixture.remote_commit(&bare, "main", "remote", "remote");
    fixture.commit_file("local", "local", "local");
    fixture.git(&["tag", "local"]);
    let repo = fixture.open(&fixture.root);
    repo.fetch("origin", &mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(fixture.git_text(&["rev-parse", "origin/main"]), remote);
    install_script(&bare.join("hooks/pre-receive"), "touch push-reached-remote");

    let options = PushOptions {
        tags: Tags::All,
        ..lease()
    };
    let mut progress = Vec::new();
    let report = repo
        .push(&options, &mut |event| progress.push(event), &Cancel::new())
        .unwrap();
    assert_eq!(report.refs.len(), 1);
    assert_eq!(
        report.refs[0].status,
        RefStatus::Rejected(Reject::NotIntegrated),
    );
    assert!(!report.upstream_set);
    assert!(progress.is_empty());
    assert!(!bare.join("push-reached-remote").exists());
    assert_eq!(remote_ref(&fixture, &bare, "refs/heads/main"), remote);
    assert!(remote_ref(&fixture, &bare, "refs/tags").is_empty());
}

#[test]
fn force_pushes_a_rebased_tip_when_the_old_tip_is_in_the_branch_reflog() {
    let (fixture, bare, base) = seeded();
    let old = fixture.commit_file("local", "local", "local");
    fixture.git(&["push", "origin", "main"]);
    fixture.git(&["switch", "-c", "alternate", &base]);
    fixture.commit_file("alternate", "alternate", "alternate");
    fixture.git(&["rebase", "alternate", "main"]);
    let head = fixture.git_text(&["rev-parse", "HEAD"]);
    assert_eq!(
        fixture
            .git_output(&["merge-base", "--is-ancestor", &old, &head])
            .status
            .code(),
        Some(1),
    );
    let repo = fixture.open(&fixture.root);
    repo.fetch("origin", &mut |_| {}, &Cancel::new()).unwrap();
    let report = repo.push(&lease(), &mut |_| {}, &Cancel::new()).unwrap();
    assert_eq!(report.refs[0].status, RefStatus::Forced);
    assert_eq!(remote_ref(&fixture, &bare, "refs/heads/main"), head);
}

#[test]
fn explicit_remote_lease_uses_its_custom_fetch_destination() {
    let (fixture, _, base) = seeded();
    let fork = fixture.bare_remote("team/fork", RemoteUrl::File);
    fixture.git(&[
        "config",
        "remote.team/fork.fetch",
        "+refs/heads/*:refs/fork-tracking/*",
    ]);
    fixture.git(&["push", "team/fork", "main"]);
    fixture.git(&["fetch", "team/fork"]);
    assert_eq!(
        fixture.git_text(&["rev-parse", "refs/fork-tracking/main"]),
        base
    );
    fixture.git(&["commit", "--amend", "-m", "rewritten"]);
    let head = fixture.git_text(&["rev-parse", "HEAD"]);
    let options = PushOptions {
        remote: Some("team/fork".into()),
        ..lease()
    };
    let report = fixture
        .open(&fixture.root)
        .push(&options, &mut |_| {}, &Cancel::new())
        .unwrap();
    assert_eq!(report.refs[0].status, RefStatus::Forced);
    assert_eq!(remote_ref(&fixture, &fork, "refs/heads/main"), head);
}

#[test]
fn tag_modes_control_lightweight_and_annotated_tags_even_with_follow_tags_config() {
    for (tags, expected) in [
        (Tags::None, ""),
        (Tags::All, "v1\nv2\nv3"),
        (Tags::CurrentBranch, "v2"),
    ] {
        let (fixture, bare, base) = seeded();
        fixture.commit_file("next", "next", "next");
        fixture.git(&["tag", "v1"]);
        fixture.git(&["tag", "-a", "v2", "-m", "annotated"]);
        fixture.git(&["switch", "-c", "alternate", &base]);
        fixture.commit_file("alternate", "alternate", "alternate");
        fixture.git(&["tag", "-a", "v3", "-m", "unreachable"]);
        fixture.git(&["switch", "main"]);
        fixture.git(&["config", "push.followTags", "true"]);
        let options = PushOptions {
            tags,
            ..PushOptions::default()
        };
        let report = fixture
            .open(&fixture.root)
            .push(&options, &mut |_| {}, &Cancel::new())
            .unwrap();
        assert_eq!(
            fixture.git_text(&["-C", bare.to_str().unwrap(), "tag", "--list"]),
            expected,
        );
        assert_eq!(
            report
                .refs
                .iter()
                .filter(|entry| entry.destination.starts_with("refs/tags/"))
                .count(),
            expected.lines().count(),
        );
    }
}

fn seeded() -> (Fixture, PathBuf, String) {
    let fixture = Fixture::new();
    let bare = fixture.bare_remote("origin", RemoteUrl::Path);
    let base = fixture.commit_file("base", "base", "base");
    fixture.git(&["push", "-u", "origin", "main"]);
    (fixture, bare, base)
}

fn remote_ref(fixture: &Fixture, bare: &Path, prefix: &str) -> String {
    fixture.git_text(&[
        "-C",
        bare.to_str().unwrap(),
        "for-each-ref",
        "--format=%(objectname)",
        prefix,
    ])
}

fn lease() -> PushOptions {
    PushOptions {
        force_with_lease: true,
        ..PushOptions::default()
    }
}
