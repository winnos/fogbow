use crate::{
    foundation::Foundation,
    input::tests::setup,
    recent_locations::{READ_GATE, Session, Snippet},
    state::navigation::{Direction, Location},
};
use gpui::{Entity, TestAppContext, VisualTestContext};
use tempest_project::DocumentKey;

struct Work {
    temp: tempfile::TempDir,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Work {
    fn new(cx: &mut TestAppContext, source: &str) -> Self {
        let (temp, owner, visual) = setup(cx, source.as_bytes());
        Self {
            temp,
            owner,
            visual,
        }
    }

    fn file(&self, name: &str, text: &str, byte: usize) -> Location {
        let path = self.temp.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        Location {
            key: DocumentKey::new(path).unwrap(),
            byte,
        }
    }

    fn seed(&mut self, places: &[Location]) {
        self.owner.update(&mut self.visual, |view, cx| {
            for place in places {
                view.history.record_visit(place.clone());
            }
            cx.notify();
        });
        self.visual.run_until_parked();
    }

    fn active(&self) -> Location {
        self.owner.read_with(&self.visual, |view, _| {
            Location::active(&view.documents).unwrap()
        })
    }

    fn press(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn open(&mut self) {
        self.press("cmd-shift-e");
        assert!(self.visual.debug_bounds("recent-locations").is_some());
    }

    fn session<T>(&self, read: impl FnOnce(&Session) -> T) -> T {
        self.owner.read_with(&self.visual, |view, _| {
            read(view.recent_locations().unwrap())
        })
    }
}

#[gpui::test]
fn the_shortcut_lists_recent_places_newest_first(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let older = work.file("older.ts", "older", 0);
    let newer = work.file("newer.ts", "newer", 0);
    work.seed(&[older.clone(), newer.clone()]);
    work.open();
    work.session(|session| {
        let places: Vec<_> = session
            .shown
            .iter()
            .map(|&index| &session.entries[index].recent.location)
            .collect();
        assert_eq!(places, [&newer, &older]);
    });
    assert!(work.visual.debug_bounds("recent-locations-row-0").is_some());
    assert!(work.visual.debug_bounds("recent-locations-row-1").is_some());
}

#[gpui::test]
fn paths_are_project_relative_even_through_a_symlinked_root(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let project = work.temp.path().join("project");
    let alias = work.temp.path().join("alias");
    let place = work.file("project/src/ledger.ts", "ledger", 0);
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    for root in [project, alias] {
        work.owner
            .update(&mut work.visual, |view, cx| view.open_project(root, cx));
        work.seed(std::slice::from_ref(&place));
        work.open();
        work.session(|session| assert_eq!(session.entries[0].path, "src/ledger.ts"));
        assert!(
            work.visual
                .debug_bounds("recent-locations-path-src/ledger.ts")
                .is_some()
        );
        work.press("escape");
    }
}

#[gpui::test]
fn empty_history_shows_the_empty_message(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    work.open();
    assert!(work.visual.debug_bounds("No recent locations").is_some());
    work.press("enter");
    work.session(|session| assert!(session.shown.is_empty()));
}

#[gpui::test]
fn enter_reopens_a_closed_file_and_records_one_back_entry(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let target = work.file("closed.ts", "😀closed", 4);
    work.press("end");
    let origin = work.active();
    work.seed(std::slice::from_ref(&target));
    work.open();
    work.press("enter");
    assert_eq!(work.active(), target);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations().is_none());
        assert!(view.editor_focused());
        assert_eq!(view.history.target(Direction::Back), Some(&origin));
    });
    work.press("cmd-[");
    assert_eq!(work.active(), origin);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.history.target(Direction::Back).is_none());
    });
}

#[gpui::test]
fn escape_closes_without_moving_the_caret_and_reopen_takes_a_new_snapshot(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let older = work.file("older.ts", "older", 0);
    let newer = work.file("newer.ts", "newer", 0);
    work.press("end");
    let origin = work.active();
    work.seed(&[older]);
    work.open();
    work.press("escape");
    assert_eq!(work.active(), origin);
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations.is_none());
        assert!(view.editor_focused());
    });
    work.seed(std::slice::from_ref(&newer));
    work.open();
    work.session(|session| assert_eq!(session.entries[0].recent.location, newer));
}

#[gpui::test]
fn a_cached_outline_supplies_the_crumb_but_a_closed_file_has_none(cx: &mut TestAppContext) {
    let mut harness = crate::outline_tests::Harness::with_default_settings(cx);
    harness.until(|view| view.active_outline().1.is_some());
    let path = harness.fixture.root.join("closed.ts");
    std::fs::write(&path, "closed").unwrap();
    let closed = Location {
        key: DocumentKey::new(path).unwrap(),
        byte: 0,
    };
    harness.owner.update(&mut harness.visual, |view, cx| {
        let doc = view.documents.active().unwrap();
        let open = Location {
            key: doc.key().unwrap().clone(),
            byte: doc.buffer.as_ref().unwrap().line_to_byte(1) + 4,
        };
        view.history.record_visit(closed);
        view.history.record_visit(open);
        cx.notify();
    });
    harness.press("cmd-shift-e");
    harness.owner.read_with(&harness.visual, |view, _| {
        let session = view.recent_locations().unwrap();
        assert_eq!(session.entries[0].crumb, "Outer › run");
        assert!(session.entries[1].crumb.is_empty());
    });
    assert!(
        harness
            .visual
            .debug_bounds("recent-locations-crumb-0")
            .is_some()
    );
    assert!(
        harness
            .visual
            .debug_bounds("recent-locations-crumb-1")
            .is_none()
    );
    harness.close();
}

#[gpui::test]
fn an_open_file_uses_the_unsaved_buffer_for_its_snippet(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "on disk\nsecond\nthird\nfourth");
    work.visual.simulate_input("unsaved ");
    work.open();
    work.session(|session| {
        let Snippet::Lines { buffer, .. } = &session.entries[0].snippet else {
            panic!("expected the open file's snippet");
        };
        assert_eq!(buffer.line(0).unwrap().to_string(), "unsaved on disk\n");
    });
    assert_eq!(
        std::fs::read_to_string(work.temp.path().join("a.ts")).unwrap(),
        "on disk\nsecond\nthird\nfourth"
    );
}

#[gpui::test]
fn a_closed_file_loads_in_the_background_and_keeps_its_row_height(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("closed.ts", "old content", 0);
    work.seed(&[place]);
    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    let pending = work.visual.debug_bounds("recent-locations-row-0").unwrap();
    work.session(|session| assert!(matches!(session.entries[0].snippet, Snippet::Pending)));
    std::fs::write(work.temp.path().join("closed.ts"), "new content").unwrap();
    release.send(()).unwrap();
    work.visual.run_until_parked();
    work.session(|session| {
        let Snippet::Lines { buffer, .. } = &session.entries[0].snippet else {
            panic!("expected the closed file's snippet");
        };
        assert_eq!(buffer.serialize(), "new content");
    });
    assert_eq!(
        work.visual
            .debug_bounds("recent-locations-row-0")
            .unwrap()
            .size,
        pending.size
    );
}

#[gpui::test]
fn a_deleted_file_has_a_static_missing_message(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("removed.ts", "gone", 0);
    std::fs::remove_file(place.key.path()).unwrap();
    work.seed(&[place]);
    work.open();
    work.session(|session| assert!(matches!(session.entries[0].snippet, Snippet::Missing)));
    assert!(work.visual.debug_bounds("File no longer exists").is_some());
}

#[gpui::test]
fn the_place_line_is_marked_and_surrounded_by_code(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "one\ntwo\nthree\nfour\nfive\nsix\n");
    let mut place = work.active();
    place.byte = "one\ntwo\n".len();
    work.seed(&[place]);
    work.open();
    work.session(|session| {
        let Snippet::Lines {
            lines, caret_line, ..
        } = &session.entries[0].snippet
        else {
            panic!("expected a snippet");
        };
        assert_eq!(*lines, 1..5);
        assert_eq!(*caret_line, 2);
    });
    assert!(
        work.visual
            .debug_bounds("recent-locations-marked-0-2")
            .is_some()
    );
    assert!(
        work.visual
            .debug_bounds("recent-locations-marked-0-1")
            .is_none()
    );
}

#[gpui::test]
fn a_short_file_at_its_first_line_keeps_the_full_row_height(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "one\ntwo\nthree\nfour\nfive");
    let long = work.active();
    let short = work.file("short.ts", "one", 0);
    work.seed(&[long, short]);
    work.open();
    let short_row = work.visual.debug_bounds("recent-locations-row-0").unwrap();
    let long_row = work.visual.debug_bounds("recent-locations-row-1").unwrap();
    assert_eq!(short_row.size.height, long_row.size.height);
    assert_eq!(short_row.bottom(), long_row.top());
    assert!(
        work.visual
            .debug_bounds("recent-locations-marked-0-0")
            .is_some()
    );
    for selector in [
        "recent-locations-line-1-1",
        "recent-locations-line-1-2",
        "recent-locations-line-1-3",
    ] {
        assert!(work.visual.debug_bounds(selector).is_some());
    }
}

#[gpui::test]
fn switching_to_another_popup_discards_a_pending_load(cx: &mut TestAppContext) {
    let mut work = Work::new(cx, "active");
    let place = work.file("closed.ts", "pending", 0);
    work.seed(&[place]);
    let (release, wait) = tokio::sync::oneshot::channel();
    READ_GATE.with(|gate| *gate.borrow_mut() = Some(wait));
    work.open();
    work.press("cmd-shift-p");
    assert!(work.visual.debug_bounds("picker-panel").is_some());
    work.owner.read_with(&work.visual, |view, _| {
        assert!(view.recent_locations.is_none())
    });
    assert!(release.send(()).is_err());
    work.press("escape");
    work.open();
    work.session(|session| assert!(matches!(session.entries[0].snippet, Snippet::Lines { .. })));
}
