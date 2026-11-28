use crate::{
    foundation::Foundation,
    input::tests::setup,
    recent_locations::Session,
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
