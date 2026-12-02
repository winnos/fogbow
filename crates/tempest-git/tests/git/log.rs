use std::{fs, io::ErrorKind};

use tempest_git::{Cancel, EdgeKind, GitError, LogFilter, LogPage, LogQuery, LogRefs};
use tempest_process::ProcessError;

use crate::support::Fixture;

fn commit(fixture: &Fixture, file: &str, content: &str, time: i64) {
    fs::write(fixture.root.join(file), content).unwrap();
    fixture.commit_at(content, 1_700_000_000 + time);
}

fn page(fixture: &Fixture, refs: LogRefs, limit: usize) -> LogPage {
    fixture
        .open(&fixture.root)
        .log(&LogQuery { refs, limit })
        .unwrap()
}

fn subjects(page: &LogPage) -> Vec<&str> {
    page.rows
        .iter()
        .map(|row| row.commit.subject.as_str())
        .collect()
}

fn fork(fixture: &Fixture, octopus: bool) {
    commit(fixture, "base", "root", 1);
    fixture.git(&["switch", "-c", "side"]);
    commit(fixture, "side", "side change", 2);
    fixture.git(&["switch", "main"]);
    if octopus {
        fixture.git(&["switch", "-c", "extra"]);
        commit(fixture, "extra", "extra change", 3);
        fixture.git(&["switch", "main"]);
    }
    commit(fixture, "main", "main change", 4);
    if octopus {
        fixture.git(&["merge", "--no-ff", "-m", "merge", "side", "extra"]);
    } else {
        fixture.git(&["merge", "--no-ff", "-m", "merge", "side"]);
    }
}

#[test]
fn linear_history_and_head_decoration() {
    let f = Fixture::new();
    commit(&f, "file", "first", 1);
    commit(&f, "file", "second", 2);
    let page = page(&f, LogRefs::Head, 100);
    assert_eq!(subjects(&page), ["second", "first"]);
    assert!(page.cursor.is_none());
    assert!(page.rows.iter().all(|row| row.lane == 0 && row.width == 1));
    let tip = &page.rows[0].commit;
    assert_eq!(tip.parents, [page.rows[1].commit.oid.clone()]);
    assert_eq!(tip.author_name, "Tempest Test");
    assert_eq!(tip.author_email, "tempest@example.invalid");
    assert_eq!(tip.author_time, 1_700_000_002);
    assert_eq!(tip.refs, ["HEAD", "refs/heads/main"]);
}

#[test]
fn fork_and_merge_keep_the_main_and_side_lanes() {
    let f = Fixture::new();
    fork(&f, false);
    let page = page(&f, LogRefs::Head, 10);
    assert_eq!(
        subjects(&page),
        ["merge", "side change", "main change", "root"]
    );
    assert_eq!(
        page.rows.iter().map(|row| row.lane).collect::<Vec<_>>(),
        [0, 1, 0, 0]
    );
    assert_eq!(page.rows[0].edges[1].kind, EdgeKind::MergeParent);
    assert_eq!(
        (page.rows[0].edges[1].from, page.rows[0].edges[1].to),
        (0, 1)
    );
}

#[test]
fn octopus_merge_has_an_edge_to_each_extra_parent() {
    let f = Fixture::new();
    fork(&f, true);
    let page = page(&f, LogRefs::Head, 10);
    let row = &page.rows[0];
    assert_eq!(row.commit.parents.len(), 3);
    assert_eq!(row.width, 3);
    assert_eq!(
        row.edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::MergeParent)
            .count(),
        2
    );
}

#[test]
fn all_includes_other_roots_and_annotated_tags_but_excludes_stashes_and_blob_tags() {
    let f = Fixture::new();
    commit(&f, "file", "first root", 1);
    f.git(&["tag", "-a", "release", "-m", "release"]);
    f.git(&["tag", "blob", "HEAD:file"]);
    fs::write(f.root.join("file"), "stashed").unwrap();
    f.git(&["stash", "push", "-m", "hidden"]);
    f.git(&["switch", "--orphan", "unrelated"]);
    commit(&f, "other", "second root", 2);
    let page = page(&f, LogRefs::All, 10);
    assert_eq!(subjects(&page), ["second root", "first root"]);
    assert!(page.rows.iter().all(|row| row.commit.parents.is_empty()));
    assert!(
        page.rows[1]
            .commit
            .refs
            .contains(&"refs/tags/release".into())
    );
    assert!(
        page.rows
            .iter()
            .all(|row| row.commit.refs.iter().all(|name| name != "refs/stash"))
    );
}

#[test]
fn small_pages_equal_one_big_page_across_a_merge() {
    let f = Fixture::new();
    fork(&f, true);
    let expected = page(&f, LogRefs::Head, 100).rows;
    let repo = f.open(&f.root);
    let mut current = repo
        .log(&LogQuery {
            refs: LogRefs::Head,
            limit: 2,
        })
        .unwrap();
    let mut rows = current.rows;
    while let Some(cursor) = current.cursor {
        current = repo.log_more(&cursor, 2).unwrap();
        rows.extend(current.rows);
    }
    assert_eq!(rows, expected);
}

#[test]
fn moving_the_start_branch_does_not_move_the_cursor() {
    let f = Fixture::new();
    commit(&f, "file", "first", 1);
    commit(&f, "file", "second", 2);
    let repo = f.open(&f.root);
    let first = repo
        .log(&LogQuery {
            refs: LogRefs::Head,
            limit: 1,
        })
        .unwrap();
    let cursor = first.cursor.unwrap();
    let expected = repo.log_more(&cursor, 1).unwrap();
    commit(&f, "file", "third", 3);
    assert_eq!(repo.log_more(&cursor, 1).unwrap(), expected);
}

#[test]
fn unborn_and_detached_heads() {
    let f = Fixture::new();
    let unborn = page(&f, LogRefs::Head, 10);
    assert!(unborn.rows.is_empty());
    assert!(unborn.cursor.is_none());
    commit(&f, "file", "first", 1);
    f.git(&["switch", "--detach"]);
    let detached = page(&f, LogRefs::Head, 10);
    assert_eq!(subjects(&detached), ["first"]);
    assert!(detached.rows[0].commit.refs.contains(&"HEAD".into()));
}

#[test]
fn explicit_ref_queries_peel_tags_and_reject_invalid_names() {
    let f = Fixture::new();
    commit(&f, "file", "first", 1);
    f.git(&["tag", "-a", "point", "-m", "point"]);
    commit(&f, "file", "second", 2);
    assert_eq!(
        subjects(&page(&f, LogRefs::Refs(vec!["point".into()]), 10)),
        ["first"]
    );
    for name in ["-x", "no-such-ref"] {
        assert!(matches!(
            f.open(&f.root).log(&LogQuery {
                refs: LogRefs::Refs(vec![name.into()]),
                limit: 10
            }),
            Err(GitError::Failed { .. })
        ));
    }
}

#[test]
fn repository_signature_config_is_disabled_and_author_names_are_lossy() {
    let f = Fixture::new();
    commit(&f, "file", "first", 1);
    let tree = f.git(&["rev-parse", "HEAD^{tree}"]);
    let mut raw = b"tree ".to_vec();
    raw.extend(tree);
    raw.extend(b"author Broken \x81 <author@example.invalid> 1700000001 +0000\ncommitter Tempest Test <tempest@example.invalid> 1700000001 +0000\nencoding UTF-8\ngpgsig -----BEGIN PGP SIGNATURE-----\n test signature\n -----END PGP SIGNATURE-----\n\nsigned commit\n");
    fs::write(f.root.join(".git/raw-commit"), raw).unwrap();
    let oid = f.git(&["hash-object", "-w", "-t", "commit", ".git/raw-commit"]);
    f.git(&[
        "update-ref",
        "refs/heads/main",
        std::str::from_utf8(&oid).unwrap().trim(),
    ]);
    f.hook("gpg-probe", "printf invoked > .git/gpg-ran; exit 1");
    f.git(&["config", "gpg.program", ".git/hooks/gpg-probe"]);
    f.git(&["config", "log.showSignature", "true"]);
    let result = page(&f, LogRefs::Head, 10);
    assert_eq!(subjects(&result), ["signed commit"]);
    assert_eq!(result.rows[0].commit.author_name, "Broken �");
    assert!(!f.root.join(".git/gpg-ran").exists());
}

fn commit_on(fixture: &Fixture, branch: &str, file: &str, time: i64) {
    fixture.git(&["switch", branch]);
    commit(fixture, file, file, time);
}

fn merge_into(fixture: &Fixture, branch: &str, message: &str, others: &[&str]) {
    fixture.git(&["switch", branch]);
    let mut args = vec!["merge", "--no-ff", "-m", message];
    args.extend(others);
    fixture.git(&args);
}

/// Follow one edge leaving `row` on `lane` down through pass-through edges
/// until it lands on the lane of a later commit.
fn landing(rows: &[tempest_git::GraphRow], row: usize, mut lane: u16) -> Option<&str> {
    for next in &rows[row + 1..] {
        if next.lane == lane {
            return Some(&next.commit.oid);
        }
        lane = next
            .edges
            .iter()
            .find(|edge| edge.kind == EdgeKind::Through && edge.from == lane)?
            .to;
    }
    None
}

#[test]
fn every_parent_edge_lands_on_its_parent_across_octopus_criss_cross_and_long_edges() {
    let f = Fixture::new();
    commit(&f, "root", "root", 1);
    f.git(&["branch", "side"]);
    commit(&f, "b", "b", 2);
    for branch in ["x", "y", "p", "q"] {
        f.git(&["branch", branch]);
    }
    for (time, file) in [(3, "side-1"), (4, "side-2"), (5, "side-3")] {
        commit_on(&f, "side", file, time);
    }
    commit_on(&f, "x", "x", 6);
    commit_on(&f, "y", "y", 7);
    commit_on(&f, "main", "c", 8);
    merge_into(&f, "main", "octopus", &["x", "y"]);
    commit_on(&f, "p", "p", 9);
    commit_on(&f, "q", "q", 10);
    merge_into(&f, "p", "p takes q", &["q"]);
    merge_into(&f, "q", "q takes p", &["p~1"]);
    merge_into(&f, "main", "main takes side", &["side"]);
    f.git(&["switch", "--orphan", "island"]);
    commit(&f, "island", "island", 11);

    let page = page(&f, LogRefs::All, 1000);
    assert!(page.cursor.is_none());
    let total = String::from_utf8(f.git(&["rev-list", "--all", "--count"])).unwrap();
    assert_eq!(page.rows.len(), total.trim().parse::<usize>().unwrap());
    let octopus = page
        .rows
        .iter()
        .find(|row| row.commit.subject == "octopus")
        .unwrap();
    assert_eq!(octopus.commit.parents.len(), 3);
    for (index, row) in page.rows.iter().enumerate() {
        assert!(row.lane < row.width, "{row:?}");
        for edge in &row.edges {
            assert!(edge.from < row.width && edge.to < row.width, "{row:?}");
        }
        let mut landed: Vec<_> = row
            .edges
            .iter()
            .filter(|edge| edge.kind != EdgeKind::Through)
            .map(|edge| {
                assert_eq!(edge.from, row.lane, "{row:?}");
                landing(&page.rows, index, edge.to).unwrap_or_else(|| {
                    panic!("edge {edge:?} of {:?} never lands", row.commit.subject)
                })
            })
            .collect();
        landed.sort_unstable();
        let mut parents: Vec<_> = row.commit.parents.iter().map(String::as_str).collect();
        parents.sort_unstable();
        assert_eq!(landed, parents, "{:?}", row.commit.subject);
        let first_parent = row
            .edges
            .iter()
            .filter(|edge| edge.kind == EdgeKind::FirstParent)
            .map(|edge| landing(&page.rows, index, edge.to).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            first_parent,
            row.commit
                .parents
                .first()
                .map(String::as_str)
                .into_iter()
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn two_branches_merged_with_the_same_commit_keep_both_paths_to_it() {
    let f = Fixture::new();
    commit(&f, "root", "root", 1);
    f.git(&["branch", "side"]);
    f.git(&["branch", "shared"]);
    commit_on(&f, "shared", "x", 2);
    commit_on(&f, "main", "a", 3);
    commit_on(&f, "side", "b", 4);
    merge_into(&f, "main", "main takes x", &["shared"]);
    merge_into(&f, "side", "side takes x", &["shared"]);

    let rows = page(&f, LogRefs::All, 20).rows;
    let x = rows.iter().find(|row| row.commit.subject == "x").unwrap();
    for (index, row) in rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.commit.parents.len() == 2)
    {
        let edge = row
            .edges
            .iter()
            .find(|edge| edge.kind == EdgeKind::MergeParent)
            .unwrap();
        assert_eq!(landing(&rows, index, edge.to), Some(x.commit.oid.as_str()));
    }
}

#[test]
fn all_includes_a_commit_reachable_only_from_detached_head() {
    let f = Fixture::new();
    assert!(page(&f, LogRefs::All, 10).rows.is_empty());
    commit(&f, "file", "attached", 1);
    f.git(&["switch", "--detach"]);
    commit(&f, "detached", "detached", 2);
    let result = page(&f, LogRefs::All, 10);
    assert_eq!(subjects(&result), ["detached", "attached"]);
    assert!(result.rows[0].commit.refs.contains(&"HEAD".into()));
}

#[test]
fn a_cancelled_log_returns_interruption() {
    let f = Fixture::new();
    commit(&f, "file", "first", 1);
    commit(&f, "file", "second", 2);
    let repo = f.open(&f.root);
    let query = LogQuery {
        refs: LogRefs::All,
        limit: 1,
    };
    let cursor = repo.log(&query).unwrap().cursor.unwrap();
    let cancel = Cancel::new();
    cancel.cancel();
    for result in [
        repo.log_filtered(&query, &LogFilter::default(), &cancel),
        repo.log_more_cancellable(&cursor, 1, &cancel),
    ] {
        assert!(
            matches!(
                result,
                Err(GitError::Process(ProcessError::Io(ref error)))
                    if error.kind() == ErrorKind::Interrupted
            ),
            "{result:?}"
        );
    }
}

fn filtered_page(fixture: &Fixture, filter: LogFilter) -> LogPage {
    fixture
        .open(&fixture.root)
        .log_filtered(
            &LogQuery {
                refs: LogRefs::Head,
                limit: 10,
            },
            &filter,
            &Cancel::new(),
        )
        .unwrap()
}

#[test]
fn author_filter_returns_a_flat_page_of_matching_commits() {
    let f = Fixture::new();
    f.git(&["config", "user.name", "A.B"]);
    commit(&f, "file", "first", 1);
    f.git(&["config", "user.name", "AxB"]);
    commit(&f, "file", "second", 2);
    let page = filtered_page(
        &f,
        LogFilter {
            author: Some("a.b".into()),
            ..LogFilter::default()
        },
    );
    assert_eq!(subjects(&page), ["first"]);
    assert!(!page.graph);
    assert!(
        page.rows
            .iter()
            .all(|row| row.lane == 0 && row.edges.is_empty() && row.width == 0)
    );
    assert!(page.cursor.is_none());
}

#[test]
fn text_filter_is_case_insensitive_and_literal() {
    let f = Fixture::new();
    commit(&f, "file", "Fix A.B", 1);
    commit(&f, "file", "Fix AxB", 2);
    f.git(&[
        "commit",
        "--allow-empty",
        "-m",
        "separate subject",
        "-m",
        "BODY: FIX A.B",
    ]);
    let page = filtered_page(
        &f,
        LogFilter {
            text: Some("fix a.b".into()),
            ..LogFilter::default()
        },
    );
    assert_eq!(subjects(&page), ["separate subject", "Fix A.B"]);
    assert!(!page.graph);
}

#[test]
fn a_filter_value_starting_with_a_dash_is_data_not_an_option() {
    let f = Fixture::new();
    f.git(&["config", "user.name", "--all"]);
    commit(&f, "file", "first", 1);
    f.git(&["config", "user.name", "Another Author"]);
    commit(&f, "file", "second", 2);
    let page = filtered_page(
        &f,
        LogFilter {
            author: Some("--all".into()),
            ..LogFilter::default()
        },
    );
    assert_eq!(subjects(&page), ["first"]);
}

#[test]
fn path_filter_keeps_the_graph_connected_through_rewritten_parents() {
    let f = Fixture::new();
    commit(&f, "-tracked[1]", "first", 1);
    commit(&f, "-tracked1", "hidden", 2);
    commit(&f, "-tracked[1]", "third", 3);
    let page = filtered_page(
        &f,
        LogFilter {
            paths: vec!["-tracked[1]".into()],
            ..LogFilter::default()
        },
    );
    assert_eq!(subjects(&page), ["third", "first"]);
    assert!(page.graph);
    let [tip, root] = &page.rows[..] else {
        unreachable!();
    };
    assert_eq!(tip.commit.parents, [root.commit.oid.clone()]);
    assert!(root.commit.parents.is_empty());
    assert_eq!(tip.edges.len(), 1);
    assert_eq!(tip.edges[0].kind, EdgeKind::FirstParent);
    assert_eq!(
        landing(&page.rows, 0, tip.edges[0].to),
        Some(root.commit.oid.as_str())
    );
    assert!(root.edges.is_empty());
}

#[test]
fn filtered_small_pages_equal_one_big_page() {
    let f = Fixture::new();
    commit(&f, "tracked", "match first", 1);
    commit(&f, "other", "match outside", 2);
    commit(&f, "tracked", "unmatched", 3);
    commit(&f, "tracked", "match last", 4);
    let repo = f.open(&f.root);
    let cancel = Cancel::new();
    for text in [None, Some("match ".into())] {
        let graph = text.is_none();
        let filter = LogFilter {
            text,
            paths: vec!["tracked".into()],
            ..LogFilter::default()
        };
        let mut query = LogQuery {
            refs: LogRefs::Head,
            limit: 10,
        };
        let full = repo.log_filtered(&query, &filter, &cancel).unwrap();
        assert_eq!(full.graph, graph);
        assert_eq!(full.rows.len(), if graph { 3 } else { 2 });

        query.limit = 1;
        let mut current = repo.log_filtered(&query, &filter, &cancel).unwrap();
        let mut rows = Vec::new();
        loop {
            assert_eq!(current.graph, graph);
            assert_eq!(current.rows.len(), 1);
            rows.extend(current.rows);
            let Some(cursor) = current.cursor else { break };
            current = repo.log_more_cancellable(&cursor, 1, &cancel).unwrap();
        }
        assert_eq!(rows, full.rows);
    }
}

#[test]
fn an_unfiltered_log_filtered_equals_log() {
    let f = Fixture::new();
    fork(&f, true);
    let repo = f.open(&f.root);
    let query = LogQuery {
        refs: LogRefs::All,
        limit: 2,
    };
    let cancel = Cancel::new();
    let filtered = repo
        .log_filtered(&query, &LogFilter::default(), &cancel)
        .unwrap();
    assert!(filtered.graph);
    assert_eq!(filtered, repo.log(&query).unwrap());
    let cursor = filtered.cursor.unwrap();
    assert_eq!(
        repo.log_more_cancellable(&cursor, 2, &cancel).unwrap(),
        repo.log_more(&cursor, 2).unwrap()
    );
}

#[test]
fn author_and_text_filters_fold_accented_case() {
    let f = Fixture::new();
    f.git(&["config", "user.name", "-ÁNH"]);
    commit(&f, "file", "-ÁNH", 1);
    f.git(&["config", "user.name", "Another Author"]);
    commit(&f, "file", "-ANH", 2);
    for filter in [
        LogFilter {
            author: Some("-ánh".into()),
            ..LogFilter::default()
        },
        LogFilter {
            text: Some("-ánh".into()),
            ..LogFilter::default()
        },
    ] {
        assert_eq!(subjects(&filtered_page(&f, filter)), ["-ÁNH"]);
    }
}
