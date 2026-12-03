use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, SystemTime},
};

use gpui::TestAppContext;
use tempest_npm::{Hint, HintRequest, Request, Response, Transport, TransportError};
use tempest_npm::{
    Lockfile,
    advisories::{Report, Store},
};
use tempest_project::TrustStore;
use tempest_text::Buffer;

use crate::{
    npm_hints::{Lookup, Sources},
    refactor_test_support::Workbench,
    state::npm_hints,
};

pub(crate) const SAMPLE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../fixtures/npm-hints-sample"
);
pub(crate) const MANIFEST: &str = include_str!("../../../fixtures/npm-hints-sample/package.json");

pub(crate) fn copy_tree(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let to = target.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &to);
        } else {
            fs::copy(entry.path(), to).unwrap();
        }
    }
}

pub(crate) struct Fixture {
    pub temp: tempfile::TempDir,
    pub root: PathBuf,
    pub sources: Sources,
}

impl Fixture {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        copy_tree(Path::new(SAMPLE), &root);
        let root = root.canonicalize().unwrap();
        let sources = Sources::isolated(temp.path().join("cache"), root.clone());
        Self {
            temp,
            root,
            sources,
        }
    }

    pub(crate) fn hints(&self, text: &str) -> Vec<Hint> {
        self.read(&Lookup::default(), &self.sources, text, None)
    }

    fn read(
        &self,
        lookup: &Lookup,
        sources: &Sources,
        text: &str,
        enabled: Option<Arc<AtomicBool>>,
    ) -> Vec<Hint> {
        lookup.read(
            sources,
            enabled,
            HintRequest {
                project_root: &self.root,
                manifest: &self.root.join("package.json"),
            },
            &TrustStore::load(self.temp.path().join("trust")),
            text,
        )
    }

    pub fn workbench(&self, cx: &mut TestAppContext) -> Workbench {
        let mut work = Workbench::new(&self.root, cx);
        work.update(|view, _, _| view.set_npm_sources(self.sources.clone()));
        work.open(&self.root.join("package.json"));
        work.update(|_, window, _| window.activate_window());
        work.settle();
        work
    }
}

fn a_hint<'a>(hints: &'a [Hint], name: &str) -> &'a Hint {
    hints.iter().find(|hint| hint.name == name).unwrap()
}

#[test]
fn an_outdated_dependency_gets_an_inlay() {
    let fixture = Fixture::new();
    let hints = fixture.hints(MANIFEST);
    let anchor = a_hint(&hints, "react").declared_range.end + 1;
    let inlays = npm_hints::inlays(&hints, &Buffer::new(MANIFEST));
    assert!(
        inlays
            .iter()
            .any(|inlay| inlay.byte == anchor && inlay.label == "→ 19.1.0")
    );
}

#[test]
fn an_up_to_date_dependency_gets_none() {
    let hints = Fixture::new().hints(MANIFEST);
    let anchor = a_hint(&hints, "left-pad").declared_range.end + 1;
    assert!(
        npm_hints::inlays(&hints, &Buffer::new(MANIFEST))
            .iter()
            .all(|inlay| inlay.byte != anchor)
    );
}

#[test]
fn inlays_follow_unsaved_edits() {
    let text = MANIFEST.replace("^18.2.0", "^19.0.0");
    let hints = Fixture::new().hints(&text);
    let anchor = a_hint(&hints, "react").declared_range.end + 1;
    assert!(
        npm_hints::inlays(&hints, &Buffer::new(&text))
            .iter()
            .all(|inlay| inlay.byte != anchor)
    );
}

#[test]
fn inlays_shift_while_composing() {
    use tempest_text::{Change, SelectionSet, Transaction};
    let hints = Fixture::new().hints(MANIFEST);
    let anchor = a_hint(&hints, "react").declared_range.end + 1;
    let mut buffer = Buffer::new(MANIFEST);
    let mut state = crate::state::inlay_hints::Hints::default();
    state.replace(0..buffer.len_bytes(), npm_hints::inlays(&hints, &buffer));
    let mark = "Việt";
    let mut selections = SelectionSet::caret(0);
    let record = Transaction::new(
        vec![Change::new(0..0, mark)],
        selections.clone(),
        SelectionSet::caret(mark.len()),
    )
    .apply(&mut buffer, &mut selections)
    .unwrap();
    let snapshot = state.snapshot().composed(&record);
    assert!(snapshot.on_row(anchor..=anchor).is_empty());
    assert_eq!(
        &*snapshot.on_row(anchor + mark.len()..=anchor + mark.len())[0].label,
        "→ 19.1.0"
    );
}

fn hover_lines(hint: &Hint) -> Vec<String> {
    npm_hints::hover(hint, SystemTime::now())
        .contents
        .into_iter()
        .map(|line| line.text)
        .collect()
}

#[test]
fn hover_lists_declared_installed_latest_and_age() {
    let hints = Fixture::new().hints(MANIFEST);
    let hint = a_hint(&hints, "react");
    assert_eq!(
        npm_hints::dependency_at(&hints, hint.name_range.start),
        Some(hint)
    );
    assert_eq!(
        npm_hints::dependency_at(&hints, hint.declared_range.start),
        Some(hint)
    );
    let lines = hover_lines(hint);
    for expected in [
        "Declared: ^18.2.0",
        "Installed: 18.2.0",
        "Latest: 19.1.0",
        "Highest in range: 18.3.1",
    ] {
        assert!(lines.iter().any(|line| line == expected));
    }
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("Source: npm cache, "))
    );
}

#[test]
fn hover_without_cached_data_says_so() {
    let hints = Fixture::new().hints(MANIFEST);
    assert!(
        hover_lines(a_hint(&hints, "uncached"))
            .iter()
            .any(|line| line.starts_with("No cached version data"))
    );
}

fn fixes_at(hints: &[Hint], name: &str) -> Vec<crate::state::npm_hints::Fix> {
    npm_hints::fixes(hints, a_hint(hints, name).declared_range.start)
}

#[test]
fn the_fix_keeps_caret_tilde_and_exact_operators() {
    let hints = Fixture::new().hints(MANIFEST);
    for (name, expected) in [
        ("react", "^19.1.0"),
        ("lodash", "~5.0.0"),
        ("is-number", "7.0.0"),
    ] {
        assert_eq!(fixes_at(&hints, name)[0].change.text(), expected);
    }
}

#[test]
fn the_fix_rewrites_only_the_version_of_an_npm_alias() {
    let hints = Fixture::new().hints(MANIFEST);
    assert_eq!(
        fixes_at(&hints, "react-compat")[0].change.text(),
        "npm:react@^19.1.0"
    );
}

#[test]
fn no_fix_for_compound_ranges_tags_and_non_registry_specs() {
    let fixture = Fixture::new();
    let hints = fixture.hints(MANIFEST);
    for name in ["compound", "tagged", "git-sample", "local-sample"] {
        assert!(fixes_at(&hints, name).is_empty(), "{name}");
    }
    let hints = fixture.hints(&MANIFEST.replace("^18.2.0", "18.x"));
    assert!(fixes_at(&hints, "react").is_empty());
}

#[test]
fn no_fix_for_a_private_registry() {
    let fixture = Fixture::new();
    let mut hints = fixture.hints(MANIFEST);
    let react = hints.iter_mut().find(|hint| hint.name == "react").unwrap();
    react.private_registry = true;
    react.upgrade_fix_allowed = false;
    assert!(fixes_at(&hints, "react").is_empty());
    assert!(
        hover_lines(a_hint(&hints, "react"))
            .iter()
            .any(|line| line.starts_with("Private registry"))
    );
}

fn store_advisory_fixture(fixture: &Fixture, checked_at: SystemTime) {
    let lockfile = Lockfile::for_audit(&fixture.root, &fixture.root).unwrap();
    let advisories = serde_json::from_str(include_str!(
        "../../../fixtures/npm-hints-sample/cached-advisories.json"
    ))
    .unwrap();
    let manifest = fixture.root.join("package.json");
    let report = Report::from_manifest(&manifest, checked_at, advisories).unwrap();
    Store::new(&fixture.sources.cache_dir)
        .save(&manifest, &lockfile, &report)
        .unwrap();
}

#[test]
fn the_second_fix_appears_only_when_it_differs_from_latest() {
    let fixture = Fixture::new();
    store_advisory_fixture(&fixture, SystemTime::now());
    let hints = fixture.hints(MANIFEST);

    let fixes = fixes_at(&hints, "react");
    assert_eq!(fixes.len(), 2);
    assert_eq!(fixes[0].label, "Update to 19.1.0 (latest)");
    assert!(
        fixes[1]
            .label
            .starts_with("Update to 18.3.1 · no advisories in the last check (")
    );
    assert_eq!(fixes[1].change.text(), "^18.3.1");

    let identical = a_hint(&hints, "is-number");
    assert_eq!(identical.safe.as_deref(), identical.latest.as_deref());
    assert_eq!(fixes_at(&hints, "is-number").len(), 1);
}

fn assert_no_candidate(hints: &[Hint], name: &str) {
    assert!(
        hover_lines(a_hint(hints, name))
            .iter()
            .all(|line| !line.contains(npm_hints::LAST_CHECK))
    );
    assert_eq!(fixes_at(hints, name).len(), 1);
}

#[test]
fn an_unflagged_dependency_gets_no_candidate_line() {
    let fixture = Fixture::new();
    store_advisory_fixture(&fixture, SystemTime::now());
    let hints = fixture.hints(MANIFEST);
    assert_no_candidate(&hints, "lodash");
    assert_no_candidate(&hints, "react-compat");
}

#[test]
fn a_report_older_than_seven_days_is_omitted() {
    let fixture = Fixture::new();
    store_advisory_fixture(
        &fixture,
        SystemTime::now() - Duration::from_secs(7 * 86400 + 1),
    );
    assert_no_candidate(&fixture.hints(MANIFEST), "react");
}

#[test]
fn a_changed_lockfile_drops_the_candidate() {
    let fixture = Fixture::new();
    store_advisory_fixture(&fixture, SystemTime::now());
    assert_eq!(fixes_at(&fixture.hints(MANIFEST), "react").len(), 2);

    let lockfile = fixture.root.join("package-lock.json");
    let before = fs::read_to_string(&lockfile).unwrap();
    fs::write(lockfile, format!("{before}\n")).unwrap();
    assert_no_candidate(&fixture.hints(MANIFEST), "react");
}

#[gpui::test]
fn one_undo_restores_the_range(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new();
    let mut work = fixture.workbench(cx);
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        view.select_at(MANIFEST.find("^18.2.0").unwrap() + 2, false, false, cx);
        view.open_intentions(window, cx);
    });
    work.until("npm intention never opened", |work| {
        work.read(|view, _| {
            view.intentions
                .as_ref()
                .and_then(|popup| popup.list.selected())
                .is_some_and(|entry| entry.title == "Update to 19.1.0 (latest)")
        })
    });
    work.keys("enter");
    assert!(work.read(|view, _| {
        view.documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string()
            .contains("^19.1.0")
    }));
    work.keys("cmd-z");
    assert_eq!(
        work.read(|view, _| view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .to_string()),
        MANIFEST
    );
}

#[test]
fn network_is_off_by_default() {
    assert!(!crate::state::settings::Settings::default().npm_check_registry);
    let fixture = Fixture::new();
    assert!(
        fixture
            .hints(MANIFEST)
            .iter()
            .any(|hint| hint.name == "react")
    );
}

#[test]
fn turning_the_setting_on_enables_the_transport() {
    struct Recording(AtomicUsize);
    impl Transport for Recording {
        fn get(&self, _: &Request) -> Result<Response, TransportError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Response {
                status: 200,
                headers: Vec::new(),
                body: include_bytes!("../../../fixtures/npm-hints-sample/packuments/react.json")
                    .to_vec(),
            })
        }
    }
    let fixture = Fixture::new();
    let (_, settings) = crate::state::settings_write::edit_npm_registry("{}", true).unwrap();
    let recording = Arc::new(Recording(AtomicUsize::new(0)));
    let sources = fixture.sources.clone().with_transport(recording.clone());
    let gate = Arc::new(AtomicBool::new(settings.npm_check_registry));
    let lookup = Lookup::default();
    fixture.read(
        &lookup,
        &sources,
        r#"{"dependencies":{"react":"^18.2.0"}}"#,
        Some(gate),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while recording.0.load(Ordering::Relaxed) == 0 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(recording.0.load(Ordering::Relaxed), 1);
}

#[test]
fn power_save_suppresses_background_lookups_and_network() {
    use crate::state::analysis::{Level, Passive, allows};
    assert!(!allows(Passive::NpmHints, Level::All, true));
    let fixture = Fixture::new();
    assert!(
        fixture
            .read(
                &Lookup::default(),
                &fixture.sources,
                MANIFEST,
                Some(Arc::new(AtomicBool::new(false)))
            )
            .iter()
            .any(|hint| hint.latest.is_some())
    );
}

#[gpui::test]
fn hover_under_power_save_still_reads_the_cache(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let fixture = Fixture::new();
    let mut work = fixture.workbench(cx);
    work.update(|view, window, cx| {
        view.set_power_save(true, cx);
        view.focus_editor(window, cx);
        view.select_at(MANIFEST.find("^18.2.0").unwrap() + 2, false, false, cx);
        assert!(view.show_hover(cx));
    });
    work.until("offline hover did not arrive", |work| {
        work.read(|view, _| view.hover_documentation.documentation.is_some())
    });
}

#[gpui::test]
fn a_package_json_outside_the_project_gets_no_hints(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let mut work = fixture.workbench(cx);
    let outside = fixture.temp.path().join("package.json");
    fs::write(&outside, MANIFEST).unwrap();
    work.open(&outside.canonicalize().unwrap());
    assert!(work.read(|view, _| {
        view.npm_document_path(view.documents.active().unwrap())
            .is_none()
    }));
}

#[gpui::test]
fn a_nested_workspace_package_json_gets_hints(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let nested = fixture.root.join("packages/nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("package.json"), MANIFEST).unwrap();
    let mut work = fixture.workbench(cx);
    work.open(&nested.join("package.json"));
    assert!(work.read(|view, _| {
        view.npm_document_path(view.documents.active().unwrap())
            .is_some()
    }));
}

#[test]
fn a_vulnerable_locked_version_gets_an_upgrade_within_the_declared_range() {
    let fixture = Fixture::new();
    store_advisory_fixture(&fixture, SystemTime::now());
    let mut hints = fixture.hints(MANIFEST);
    let react = hints.iter_mut().find(|hint| hint.name == "react").unwrap();
    assert_eq!(react.safe.as_deref(), Some("18.3.1"));
    assert_eq!(react.safe, react.compatible);
    react.latest.clone_from(&react.compatible);
    let anchor = react.declared_range.end + 1;
    let fixes = fixes_at(&hints, "react");
    let inlays = npm_hints::inlays(&hints, &Buffer::new(MANIFEST));
    assert_eq!(fixes.len(), 1);
    assert!(fixes[0].label.contains(npm_hints::LAST_CHECK));
    assert_eq!(fixes[0].change.text(), "^18.3.1");
    assert!(
        inlays
            .iter()
            .any(|inlay| inlay.byte == anchor && inlay.label == "→ 18.3.1")
    );
}
