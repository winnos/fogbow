use std::{fs, path::PathBuf};

use gpui::{AnyWindowHandle, Entity, EntityInputHandler, TestAppContext, VisualTestContext, size};
use tempest_text::{Change, EditKind, Transaction};

use crate::{
    actions,
    foundation::Foundation,
    git::GitSession,
    git_gutter_tests::click,
    git_test_support::{Fixture, WAIT},
    state::{
        actions::ActionId,
        dialog::Choice,
        git::{Off, Repo},
        theme::Appearance,
        vcs::{self, Page},
    },
    theme_adapter::{ThemeAdapter, length},
};

const FILE: &str = "src.rs";

fn branches() -> Fixture {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "main\n");
    fixture.git(&["switch", "-c", "local-topic"]);
    fixture.commit_file(FILE, "topic\n");
    fixture.git(&["switch", "main"]);
    fixture.bare_remote();
    fixture.git(&["push", "origin", "main", "main:refs/heads/remote-only"]);
    fixture.git(&["remote", "set-head", "origin", "main"]);
    fixture
}

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    window: AnyWindowHandle,
}

impl Harness {
    fn new(fixture: Fixture, cx: &mut TestAppContext) -> Self {
        Self::with_project(fixture, true, cx)
    }

    fn with_project(fixture: Fixture, install: bool, cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let started = install.then(|| {
            let git_dir = tempest_git::discover(&fixture.root).unwrap().git_dir;
            GitSession::start(fixture.open(), &git_dir, &fixture.support).unwrap()
        });
        let project = if install {
            fixture.root.clone()
        } else {
            let plain = fixture.root.with_file_name("plain");
            fs::create_dir_all(&plain).unwrap();
            plain
        };
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.open_project(project, cx);
            if let Some(started) = started {
                view.install_git_session(started, cx);
            }
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let visual = VisualTestContext::from_window(window.into(), cx);
        let mut h = Self {
            fixture,
            owner,
            visual,
            window: window.into(),
        };
        if install {
            h.read(|view| {
                view.git
                    .session
                    .as_ref()
                    .unwrap()
                    .watch_ready
                    .recv_timeout(WAIT)
                    .unwrap();
            });
            h.drain();
        }
        h
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut gpui::Context<Foundation>) -> R,
    ) -> R {
        self.owner.update(&mut self.visual, f)
    }

    fn click(&mut self, selector: &'static str) {
        self.visual.run_until_parked();
        let bounds = self.visual.debug_bounds(selector).expect("visible element");
        click(&mut self.visual, bounds.center());
        self.visual.run_until_parked();
    }

    fn action(&mut self, id: ActionId) {
        self.visual
            .update(|window, app| window.dispatch_action(actions::action(id), app));
        self.visual.run_until_parked();
    }

    fn drain(&mut self) {
        self.visual.run_until_parked();
        self.read(|view| view.git.session.as_ref().unwrap().drain());
        self.visual.run_until_parked();
    }

    fn popup(&mut self) {
        self.click("toolbar-vcs");
        assert!(matches!(self.page(), Page::Branches));
    }

    fn page(&self) -> Page {
        self.read(|view| {
            view.popup
                .as_ref()
                .unwrap()
                .branches
                .as_ref()
                .unwrap()
                .page
                .clone()
        })
    }

    fn items(&self) -> Vec<(String, bool)> {
        self.read(|view| {
            let popup = &view.popup.as_ref().unwrap().state;
            popup
                .filtered
                .iter()
                .map(|row| {
                    let item = &popup.items[row.index];
                    (item.text.clone(), item.enabled)
                })
                .collect()
        })
    }

    fn labels(&self) -> Vec<String> {
        self.items().into_iter().map(|(label, _)| label).collect()
    }

    fn select(&mut self, query: &str) {
        self.visual.simulate_input(query);
        self.visual.simulate_keystrokes("enter");
    }

    fn mark(&mut self, text: &str) {
        self.visual.update(|window, app| {
            self.owner.update(app, |view, cx| {
                view.replace_and_mark_text_in_range(None, text, None, window, cx);
            })
        });
        self.visual.run_until_parked();
    }

    fn open_file(&mut self) -> PathBuf {
        let path = self.fixture.root.join(FILE);
        self.update(|view, cx| view.open_document(path.clone(), cx));
        self.visual.run_until_parked();
        path
    }

    fn edit(&mut self, text: &str) {
        self.update(|view, _| {
            let id = view.documents.active.unwrap();
            let doc = view.documents.get_mut(id).unwrap();
            let selections = doc.selections.clone();
            let tx = Transaction::new(
                vec![Change::new(
                    0..doc.buffer.as_ref().unwrap().len_bytes(),
                    text.to_owned(),
                )],
                selections.clone(),
                selections,
            );
            doc.apply(&tx, EditKind::Isolated, std::time::Duration::ZERO)
                .unwrap();
        });
    }

    fn current(&self) -> String {
        self.fixture.git(&["branch", "--show-current"])
    }
}

#[gpui::test]
fn the_widget_shows_the_current_branch(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    assert_eq!(h.read(Foundation::vcs_label).as_deref(), Some("main"));
    h.popup();
    let widget = h.visual.debug_bounds("toolbar-vcs").unwrap();
    let panel = h.visual.debug_bounds("picker-panel").unwrap();
    assert_eq!(widget.left(), panel.left());
    assert_eq!(widget.bottom(), panel.top());
}

#[gpui::test]
fn a_switch_made_outside_updates_the_widget(cx: &mut TestAppContext) {
    let h = Harness::new(branches(), cx);
    h.read(|view| {
        let session = view.git.session.as_ref().unwrap();
        while session.snapshots.try_recv().is_ok() {}
    });
    h.fixture.git(&["switch", "local-topic"]);
    h.read(|view| {
        view.git
            .session
            .as_ref()
            .unwrap()
            .snapshots
            .recv_timeout(WAIT)
            .unwrap()
    });
    h.visual.run_until_parked();
    assert_eq!(
        h.read(Foundation::vcs_label).as_deref(),
        Some("local-topic")
    );
}

#[gpui::test]
fn the_widget_is_absent_without_a_repository(cx: &mut TestAppContext) {
    let mut h = Harness::with_project(Fixture::new(), false, cx);
    h.visual.run_until_parked();
    assert!(h.read(Foundation::vcs_label).is_none());
    assert!(h.visual.debug_bounds("toolbar-vcs").is_none());
}

#[test]
fn git_off_states_name_their_reason() {
    use crate::state::git::Ready;
    use tempest_git::{Head, Sequence};
    let ready = |branch: Option<&str>, oid: Option<&str>| {
        Repo::Ready(Ready {
            worktree: "/repo".into(),
            head: Head {
                branch: branch.map(str::to_owned),
                oid: oid.map(str::to_owned),
            },
            entries: Vec::new(),
            sequence: Sequence::None,
        })
    };
    for (repo, label) in [
        (Repo::Off(Off::Untrusted), "Git off — folder not trusted"),
        (
            Repo::Off(Off::UntrustedWorktree("/repo".into())),
            "Git off — repository not trusted",
        ),
        (Repo::Off(Off::GitNotFound), "Git not found"),
        (ready(Some("main"), None), "main (no commits)"),
        (ready(None, Some("a23456789")), "a234567 (detached)"),
    ] {
        assert_eq!(vcs::widget_label(&repo).as_deref(), Some(label));
    }
}

#[gpui::test]
fn the_title_never_overlaps_the_widget_at_a_narrow_toolbar_width(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.open_file();
    let mut both_visible = false;
    for width in [900., 680., 560.] {
        h.visual
            .simulate_window_resize(h.window, size(length(width), length(620.)));
        h.visual.run_until_parked();
        if let Some(widget) = h.visual.debug_bounds("toolbar-vcs")
            && let Some(title) = h.visual.debug_bounds("toolbar-title")
        {
            assert!(title.left() >= widget.right());
            both_visible = true;
        }
    }
    assert!(both_visible);
}

#[gpui::test]
fn the_popup_lists_actions_then_local_then_remote(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    assert_eq!(
        h.labels(),
        [
            "New Branch…",
            "Local",
            "local-topic",
            "main",
            "Remote",
            "origin/main",
            "origin/remote-only",
        ]
    );
}

#[gpui::test]
fn group_headers_are_skipped_and_hidden_while_searching(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    let items = h.items();
    assert_eq!(items[1], ("Local".into(), false));
    assert_eq!(items[4], ("Remote".into(), false));
    h.visual.simulate_keystrokes("down");
    assert_eq!(
        h.read(|view| view.popup.as_ref().unwrap().state.selected),
        Some(2)
    );
    h.visual.simulate_input("local");
    assert_eq!(h.labels(), ["local-topic"]);
}

#[gpui::test]
fn typing_filters_branches(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    h.visual.simulate_input("remote-only");
    assert_eq!(h.labels(), ["origin/remote-only"]);
}

#[gpui::test]
fn enter_on_a_branch_opens_its_actions(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    h.select("local-topic");
    assert!(matches!(h.page(), Page::Actions(_)));
    assert_eq!(
        h.labels(),
        ["Checkout", "New Branch from 'local-topic'…", "Delete"]
    );
}

#[gpui::test]
fn checkout_switches_the_branch(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    let path = h.open_file();
    h.popup();
    h.select("local-topic");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(h.current(), "local-topic");
    assert_eq!(fs::read_to_string(path).unwrap(), "topic\n");
    assert_eq!(
        h.read(|view| view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()),
        "topic\n"
    );
}

#[gpui::test]
fn checkout_saves_dirty_buffers_first(cx: &mut TestAppContext) {
    let fixture = branches();
    fixture.git(&["branch", "same-head"]);
    let mut h = Harness::new(fixture, cx);
    let path = h.open_file();
    h.edit("unsaved\n");
    h.popup();
    h.select("same-head");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(h.current(), "same-head");
    assert_eq!(fs::read_to_string(path).unwrap(), "unsaved\n");
    assert!(!h.read(|view| view.documents.active().unwrap().dirty));
}

#[gpui::test]
fn a_save_conflict_stops_the_checkout(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    let path = h.open_file();
    h.edit("unsaved\n");
    fs::write(&path, "outside modification\n").unwrap();
    h.popup();
    h.select("local-topic");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert!(h.read(Foundation::save_conflict_visible));
    assert_eq!(h.current(), "main");
    assert_eq!(fs::read_to_string(path).unwrap(), "outside modification\n");
}

#[gpui::test]
fn a_refused_checkout_shows_gits_message(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.open_file();
    h.edit("unsaved\n");
    h.popup();
    h.select("local-topic");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(h.current(), "main");
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("would be overwritten")
    }));
}

#[gpui::test]
fn checkout_of_a_remote_branch_creates_a_tracking_branch(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    h.select("remote-only");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(h.current(), "remote-only");
    assert_eq!(
        h.fixture.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/remote-only"
    );
}

#[gpui::test]
fn new_branch_from_a_selected_branch_starts_there(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    h.select("local-topic");
    h.visual.simulate_keystrokes("down enter");
    assert!(matches!(h.page(), Page::Name(Some(_))));
    h.select("from-topic");
    h.drain();
    assert_eq!(h.current(), "from-topic");
    assert_eq!(
        h.fixture.git(&["rev-parse", "HEAD"]),
        h.fixture.git(&["rev-parse", "local-topic"])
    );
}

#[gpui::test]
fn delete_asks_then_deletes(cx: &mut TestAppContext) {
    let fixture = branches();
    fixture.git(&["branch", "done"]);
    let mut h = Harness::new(fixture, cx);
    h.popup();
    h.select("done");
    h.visual.simulate_keystrokes("down down enter");
    assert!(h.read(|view| view.dialog.as_ref().unwrap().title.contains("done")));
    assert_eq!(h.fixture.git(&["branch", "--list", "done"]), "  done");
    h.update(|view, cx| view.respond_dialog(Choice::DeleteBranch, cx));
    h.drain();
    assert!(h.fixture.git(&["branch", "--list", "done"]).is_empty());
}

#[gpui::test]
fn an_unmerged_branch_asks_again_before_forcing(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    let tip = h.fixture.git(&["rev-parse", "local-topic"]);
    h.popup();
    h.select("local-topic");
    h.visual.simulate_keystrokes("down down enter");
    h.update(|view, cx| view.respond_dialog(Choice::DeleteBranch, cx));
    h.drain();
    h.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        assert!(dialog.body.contains(vcs::short_oid(&tip)));
        assert!(
            dialog
                .buttons
                .iter()
                .any(|button| button.choice == Choice::ForceDeleteBranch)
        );
    });
    assert_eq!(h.fixture.git(&["rev-parse", "local-topic"]), tip);
    h.update(|view, cx| view.respond_dialog(Choice::ForceDeleteBranch, cx));
    h.drain();
    assert!(
        h.fixture
            .git(&["branch", "--list", "local-topic"])
            .is_empty()
    );
}

#[gpui::test]
fn the_current_branch_offers_no_delete(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    h.select("main");
    assert_eq!(
        h.items(),
        [
            ("Checkout".into(), false),
            ("New Branch from 'main'…".into(), true),
        ]
    );
}

#[gpui::test]
fn the_whole_flow_works_from_the_keyboard(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.visual.simulate_keystrokes("cmd-shift-p");
    h.select("Branches");
    h.visual.run_until_parked();
    h.visual
        .update(|window, app| window.simulate_next_frame(app));
    h.visual.run_until_parked();
    assert!(matches!(h.page(), Page::Branches));
    h.select("local-topic");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(h.current(), "local-topic");
}

#[gpui::test]
fn enter_while_composing_in_the_branch_search_accepts_nothing(cx: &mut TestAppContext) {
    let fixture = branches();
    fixture.git(&["branch", "tiếng"]);
    let mut h = Harness::new(fixture, cx);
    h.popup();
    h.mark("tiếng");
    assert_eq!(h.labels(), ["tiếng"]);
    h.visual.simulate_keystrokes("enter");
    assert!(matches!(h.page(), Page::Branches));
    assert!(h.read(|view| view.line_input.as_ref().unwrap().composition().is_none()));
    h.visual.simulate_keystrokes("enter");
    assert!(matches!(h.page(), Page::Actions(_)));
}

#[gpui::test]
fn the_branch_name_field_marks_telex_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.action(ActionId::NewBranch);
    h.mark("tiếng");
    h.read(|view| {
        let input = view.line_input.as_ref().unwrap();
        assert_eq!(input.text(), "tiếng");
        assert!(input.composition().is_some());
    });
}

#[gpui::test]
fn enter_while_composing_commits_the_mark_and_creates_no_branch(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.action(ActionId::NewBranch);
    h.mark("tiếng");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert!(matches!(h.page(), Page::Name(None)));
    assert!(h.read(|view| view.line_input.as_ref().unwrap().composition().is_none()));
    assert!(h.fixture.git(&["branch", "--list", "tiếng"]).is_empty());
}

#[gpui::test]
fn enter_after_composing_creates_the_branch(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.action(ActionId::NewBranch);
    h.mark("tiếng");
    h.visual.simulate_keystrokes("enter enter");
    h.drain();
    assert_eq!(h.current(), "tiếng");
}

#[gpui::test]
fn an_invalid_name_shows_the_reason_and_enter_does_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.action(ActionId::NewBranch);
    h.select("main");
    let has_message = h.read(|view| {
        let popup = view.popup.as_ref().unwrap();
        popup
            .branches
            .as_ref()
            .unwrap()
            .name_message(popup.state.query())
            .unwrap()
            .contains("already exists")
    });
    assert!(has_message);
    h.visual.simulate_keystrokes("cmd-a");
    h.select("bad name");
    assert!(matches!(h.page(), Page::Name(None)));
    assert_eq!(h.current(), "main");
}

#[gpui::test]
fn escape_cancels_the_input(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.action(ActionId::NewBranch);
    h.mark("tiếng");
    h.visual.simulate_keystrokes("escape");
    assert!(h.read(|view| view.popup.is_none() && view.line_input.is_none()));
    assert!(h.fixture.git(&["branch", "--list", "tiếng"]).is_empty());
}
