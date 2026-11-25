use std::fs;

use tempest_git::{SyncError, Upstream};

use crate::support::{Fixture, RemoteUrl};

#[test]
fn lists_file_and_path_remotes_in_git_order() {
    let fixture = Fixture::new();
    let repo = fixture.open(&fixture.root);
    assert!(repo.remotes().unwrap().is_empty());
    fixture.bare_remote("zeta", RemoteUrl::Path);
    fixture.bare_remote("origin", RemoteUrl::File);
    assert_eq!(repo.remotes().unwrap(), ["origin", "zeta"]);
}

#[test]
fn resolves_the_current_branches_remote_upstream() {
    let fixture = Fixture::new();
    let bare = fixture.bare_remote("origin", RemoteUrl::File);
    let repo = fixture.open(&fixture.root);
    assert_eq!(repo.upstream().unwrap(), None);
    fs::write(fixture.root.join("main.txt"), "main").unwrap();
    fixture.commit_all("main");
    assert_eq!(repo.upstream().unwrap(), None);

    fixture.git(&["push", "-u", "origin", "HEAD:refs/heads/tracked"]);
    assert_eq!(
        repo.upstream().unwrap(),
        Some(Upstream {
            remote: "origin".into(),
            branch: "tracked".into(),
            tracking_ref: "refs/remotes/origin/tracked".into(),
        })
    );
    fixture.remote_commit(&bare, "tracked", "from-remote.txt", "remote change");
    fixture.git(&[
        "config",
        "remote.origin.fetch",
        "+refs/heads/other:refs/remotes/origin/other",
    ]);
    assert_eq!(repo.upstream().unwrap(), None);

    fixture.git(&["branch", "local"]);
    fixture.git(&["branch", "--set-upstream-to", "local"]);
    assert_eq!(repo.upstream().unwrap(), None);
    fixture.git(&["switch", "--detach", "HEAD"]);
    assert!(matches!(repo.upstream(), Err(SyncError::DetachedHead)));
}
