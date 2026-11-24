use std::{fs, path::Path};

use tempest_runany::{
    Catalog, EntryKind, HistoryEntry, Query, RunConfiguration, Source, Suggestion, Target, suggest,
};

fn project(manifest: &str) -> (tempfile::TempDir, Catalog) {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("package.json"), manifest).unwrap();
    fs::write(root.path().join("pnpm-lock.yaml"), "").unwrap();
    let catalog = Catalog::discover(root.path()).unwrap();
    (root, catalog)
}

fn catalog() -> (tempfile::TempDir, Catalog) {
    project(r#"{"scripts":{"dev":"echo ready","build":"echo built"}}"#)
}

fn config(name: &str, cwd: &Path) -> RunConfiguration {
    RunConfiguration {
        name: name.into(),
        target: Target::Command {
            line: "echo configured".into(),
            cwd: cwd.to_owned(),
        },
    }
}

fn entry(line: &str, kind: EntryKind, last_run_ms: u64) -> HistoryEntry {
    HistoryEntry {
        line: line.into(),
        kind,
        package_dir: None,
        last_run_ms,
        count: 1,
    }
}

fn query<'a>(
    line: &'a str,
    catalog: &'a Catalog,
    configurations: &'a [RunConfiguration],
    history: &'a [HistoryEntry],
) -> Query<'a> {
    Query {
        line,
        catalog,
        configurations,
        history,
        limit: 20,
    }
}

fn displays(suggestions: &[Suggestion]) -> Vec<&str> {
    suggestions
        .iter()
        .map(|item| item.display.as_str())
        .collect()
}

#[test]
fn empty_query_lists_recent_then_configurations_then_scripts() {
    let (_root, catalog) = catalog();
    let configs = [
        config("Z config", catalog.root()),
        config("A config", catalog.root()),
    ];
    let history = [
        entry("older", EntryKind::Command, 10),
        entry("newer", EntryKind::Command, 20),
    ];
    let items = suggest(&query(" \t", &catalog, &configs, &history));
    assert_eq!(
        displays(&items),
        [
            "newer",
            "older",
            "Z config",
            "A config",
            "pnpm run dev",
            "pnpm run build"
        ]
    );
    assert!(items.iter().all(|item| item.matched.is_empty()));
    assert_eq!(
        items[0].target,
        Target::Command {
            line: "newer".into(),
            cwd: catalog.root().to_owned()
        }
    );
}

#[test]
fn exact_beats_prefix_beats_fuzzy() {
    let (_root, catalog) = catalog();
    let configs = [config("abzz", catalog.root()), config("ab", catalog.root())];
    let history = [
        entry("abZZ", EntryKind::Command, 2),
        entry("_ab", EntryKind::Command, 4),
    ];
    let items = suggest(&query(" ab ", &catalog, &configs, &history));
    assert_eq!(displays(&items), ["ab", "abZZ", "abzz", "_ab"]);
    let matched_prefix = 0..2;
    assert_eq!(items[0].matched, std::slice::from_ref(&matched_prefix));
    assert_eq!(items[1].matched, std::slice::from_ref(&matched_prefix));

    let configs = [config("aB", catalog.root()), config("abz", catalog.root())];
    let items = suggest(&query("ab", &catalog, &configs, &[]));
    assert_eq!(displays(&items), ["abz", "aB", "ab"]);
}

#[test]
fn higher_fuzzy_score_wins_inside_a_class() {
    let (_root, catalog) = catalog();
    let configs = [
        config("x ab", catalog.root()),
        config("x a---------b", catalog.root()),
    ];
    let history = [entry("x a_________b", EntryKind::Command, 10)];
    let items = suggest(&query("ab", &catalog, &configs, &history));
    assert_eq!(items[0].display, "x ab");
    assert_eq!(items[0].source, Source::Configuration);
    assert_eq!(items.last().unwrap().source, Source::Typed);
}

#[test]
fn recent_beats_configuration_beats_script_on_equal_scores() {
    let (_root, catalog) = catalog();
    let configs = [config("pnpm run build", catalog.root())];
    let history = [entry("pnpm run build", EntryKind::Command, 20)];
    let items = suggest(&query("pnb", &catalog, &configs, &history));
    assert_eq!(
        items.iter().map(|item| item.source).collect::<Vec<_>>(),
        [
            Source::Recent,
            Source::Configuration,
            Source::Script,
            Source::Typed
        ]
    );
    assert_eq!(&displays(&items)[..3], ["pnpm run build"; 3]);
}

#[test]
fn later_runs_win_among_recent_entries() {
    let (_root, catalog) = catalog();
    let history = [
        entry("echo alpha", EntryKind::Command, 10),
        entry("echo zeta", EntryKind::Command, 20),
    ];
    let items = suggest(&query("echo", &catalog, &[], &history));
    assert_eq!(displays(&items), ["echo zeta", "echo alpha", "echo"]);
}

#[test]
fn ties_fall_back_to_display_text() {
    let (_root, catalog) = catalog();
    let configs = [
        config("Build zebra", catalog.root()),
        config("Build alpha", catalog.root()),
    ];
    let items = suggest(&query("Build", &catalog, &configs, &[]));
    assert_eq!(&displays(&items)[..2], ["Build alpha", "Build zebra"]);
}

#[test]
fn a_run_script_keeps_its_script_route_and_gains_recency() {
    let (root, _) = project(r#"{"workspaces":["member"]}"#);
    let member = root.path().join("member");
    fs::create_dir(&member).unwrap();
    fs::write(
        member.join("package.json"),
        r#"{"name":"site","scripts":{"dev":"echo ready"}}"#,
    )
    .unwrap();
    let catalog = Catalog::discover(root.path()).unwrap();
    let history = [entry("pnpm run dev (site)", EntryKind::Script, 20)];
    let items = suggest(&query("", &catalog, &[], &history));
    assert_eq!(displays(&items), ["pnpm run dev (site)"]);
    assert_eq!(items[0].source, Source::Recent);
    assert_eq!(items[0].kind, EntryKind::Script);
    assert_eq!(
        items[0].target,
        Target::Script {
            package_dir: member.canonicalize().unwrap(),
            script: "dev".into()
        }
    );
}

#[test]
fn drops_history_for_scripts_and_configurations_that_no_longer_exist() {
    let (_root, catalog) = catalog();
    let configs = [config("Build", catalog.root())];
    let history = [
        entry("pnpm run removed", EntryKind::Script, 20),
        entry("Removed", EntryKind::Config, 30),
        entry("Build", EntryKind::Config, 40),
    ];
    let items = suggest(&query("", &catalog, &configs, &history));
    assert_eq!(
        displays(&items),
        ["Build", "pnpm run dev", "pnpm run build"]
    );
    assert_eq!(items[0].source, Source::Recent);
    assert_eq!(items[0].kind, EntryKind::Config);
    assert_eq!(items[0].target, configs[0].target);
}

#[test]
fn appends_the_typed_line_last() {
    let (_root, catalog) = catalog();
    let items = suggest(&query(" pnpm run ", &catalog, &[], &[]));
    assert_eq!(
        displays(&items),
        ["pnpm run build", "pnpm run dev", "pnpm run"]
    );
    let typed = items.last().unwrap();
    assert_eq!(typed.source, Source::Typed);
    assert_eq!(typed.kind, EntryKind::Command);
    assert_eq!(
        typed.target,
        Target::Command {
            line: "pnpm run".into(),
            cwd: catalog.root().to_owned()
        }
    );
}

#[test]
fn omits_the_typed_line_when_a_candidate_is_identical() {
    let (_root, catalog) = catalog();
    let items = suggest(&query("pnpm run dev", &catalog, &[], &[]));
    assert_eq!(displays(&items), ["pnpm run dev"]);
    assert_eq!(items[0].source, Source::Script);
}

#[test]
fn a_typed_script_form_targets_the_script() {
    let (_root, catalog) = catalog();
    let items = suggest(&query("pnpm run 'dev'", &catalog, &[], &[]));
    let typed = items.last().unwrap();
    assert_eq!(typed.source, Source::Typed);
    assert_eq!(typed.kind, EntryKind::Script);
    assert_eq!(
        typed.target,
        Target::Script {
            package_dir: catalog.root().to_owned(),
            script: "dev".into()
        }
    );
}

#[test]
fn respects_the_limit_and_keeps_the_typed_line() {
    let (_root, catalog) = catalog();
    for (limit, expected) in [
        (0, &[][..]),
        (1, &["pnpm"][..]),
        (2, &["pnpm run build", "pnpm"][..]),
    ] {
        let items = suggest(&Query {
            limit,
            ..query("pnpm", &catalog, &[], &[])
        });
        assert_eq!(displays(&items), expected);
    }
}

#[test]
fn returns_ranges_on_character_boundaries() {
    let (_root, catalog) = catalog();
    let configs = [config("é 🙂 shell", catalog.root())];
    let items = suggest(&query("é🙂", &catalog, &configs, &[]));
    assert_eq!(items[0].matched, [0..2, 3..7]);
    assert_eq!(
        items[0]
            .matched
            .iter()
            .map(|r| &items[0].display[r.clone()])
            .collect::<Vec<_>>(),
        ["é", "🙂"]
    );
    let items = suggest(&query("e🙂", &catalog, &configs, &[]));
    assert_eq!(displays(&items), ["e🙂"]);
}

#[test]
fn ranking_is_the_same_across_calls() {
    let (_root, catalog) = catalog();
    let configs = [config("rebuild", catalog.root())];
    let history = [entry("pnpm run build", EntryKind::Script, 50)];
    let query = query("bld", &catalog, &configs, &history);
    let first = suggest(&query);
    assert_eq!(first.len(), 3);
    assert_eq!(suggest(&query), first);
}
