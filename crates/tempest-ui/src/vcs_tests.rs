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
        vcs::{self, Page, SyncOperation},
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
fn the_branch_chip_truncates_before_it_collapses(cx: &mut TestAppContext) {
    let fixture = branches();
    let branch = "a-branch-name-long-enough-to-truncate-in-a-narrow-window";
    fixture.git(&["switch", "-c", branch]);
    let mut h = Harness::new(fixture, cx);
    h.visual.simulate_resize(size(length(1440.), length(620.)));
    h.visual.run_until_parked();
    let natural = h.visual.debug_bounds("toolbar-vcs").unwrap().size.width;
    let mut truncated = false;
    for width in (320..=900).rev().step_by(10) {
        h.visual
            .simulate_resize(size(length(width as f32), length(620.)));
        h.visual.run_until_parked();
        if let Some(chip) = h.visual.debug_bounds("toolbar-vcs") {
            truncated |= chip.size.width < natural;
        } else {
            assert!(truncated);
            h.click("toolbar-overflow");
            h.read(|view| {
                let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
                assert_eq!(row.title(), format!("Branch: {branch}…"));
                assert!(row.enabled);
            });
            h.visual.simulate_keystrokes("down enter");
            h.visual.run_until_parked();
            assert!(matches!(h.page(), Page::Branches));
            return;
        }
    }
    panic!("branch chip never collapsed");
}

#[cfg(target_os = "macos")]
#[test]
fn the_project_label_truncates_on_one_line_beside_the_branch_widget() {
    use gpui::{AvailableSpace, Styled, StyledText};

    let cx = &mut TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        std::sync::Arc::new(gpui_apple::AppleTextSystem::new()),
    );
    let mut h = Harness::new(branches(), cx);
    h.visual.simulate_scale_factor_change(1.);
    h.visual
        .simulate_window_resize(h.window, size(length(1440.), length(900.)));
    let long = "commit-repository-with-a-long-project-name";
    let line = h
        .visual
        .update(|_, cx| length(cx.global::<ThemeAdapter>().scales.typography.ui_md.line));
    for name in ["commit-repository", long] {
        h.update(|view, cx| {
            view.project_root = Some(view.project_root.as_ref().unwrap().with_file_name(name));
            cx.notify();
        });
        h.visual.run_until_parked();
        let label = h.visual.debug_bounds("toolbar-project-label").unwrap();
        let chip = h.visual.debug_bounds("toolbar-project").unwrap();
        let branch = h.visual.debug_bounds("toolbar-vcs").unwrap();
        assert!(chip.right() <= branch.left());
        assert!(label.left() >= chip.left() && label.right() < chip.right());
        assert_eq!(label.size.height, line, "{name} must occupy one line");

        if name == long {
            let text = StyledText::new(name);
            let layout = text.layout().clone();
            h.visual.draw(
                label.origin,
                label.size.map(AvailableSpace::Definite),
                |_, cx| {
                    let a = cx.global::<ThemeAdapter>();
                    crate::toolbar::project_label(text, a)
                        .w(label.size.width)
                        .font_family(a.ui_family())
                        .text_size(length(a.scales.typography.ui_md.size))
                        .line_height(line)
                },
            );
            let displayed = layout.text();
            let prefix = displayed.strip_suffix('…').unwrap();
            assert!(!prefix.is_empty() && prefix.len() < name.len() && name.starts_with(prefix));
        }
    }
}

#[gpui::test]
fn the_popup_lists_actions_then_local_then_remote(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    h.popup();
    assert_eq!(
        h.labels(),
        [
            "New Branch…",
            "Update Project",
            "Push",
            "Fetch",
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
    assert_eq!(items[4], ("Local".into(), false));
    assert_eq!(items[7], ("Remote".into(), false));
    h.visual.simulate_keystrokes("down down down down");
    assert_eq!(
        h.read(|view| view.popup.as_ref().unwrap().state.selected),
        Some(5)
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

fn tracked() -> Fixture {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fixture.bare_remote();
    fixture.git(&["push", "--set-upstream", "origin", "main"]);
    fixture
}

fn advance_remote(fixture: &Fixture) {
    // Work in a separate clone so the attached repository must actually fetch.
    let remote = fixture.root.with_file_name("remote.git");
    let second = fixture.root.with_file_name("second");
    fixture.git(&["clone", remote.to_str().unwrap(), second.to_str().unwrap()]);
    let git = |args: &[&str]| tempest_git::fixture::git(&second, args).unwrap();
    fs::write(second.join(FILE), "upstream\n").unwrap();
    git(&["commit", "-am", "Advance upstream"]);
    git(&["push", "origin", "main"]);
    git(&["push", "origin", "main:refs/heads/remote-topic"]);
}

#[gpui::test]
fn fetch_brings_a_new_remote_branch_into_the_popup(cx: &mut TestAppContext) {
    let mut h = Harness::new(tracked(), cx);
    advance_remote(&h.fixture);
    h.popup();
    assert!(!h.labels().contains(&"origin/remote-topic".into()));
    h.select("Fetch");
    h.drain();
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Fetch complete")
    );
    h.popup();
    assert!(h.labels().contains(&"origin/remote-topic".into()));
}

#[gpui::test]
fn update_fast_forwards_and_reloads_open_files(cx: &mut TestAppContext) {
    let mut h = Harness::new(tracked(), cx);
    h.open_file();
    advance_remote(&h.fixture);
    h.popup();
    h.select("Update Project");
    h.drain();
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Project updated")
    );
    assert_eq!(
        h.fixture.git(&["rev-parse", "HEAD"]),
        h.fixture.git(&["rev-parse", "origin/main"])
    );
    assert_eq!(
        h.read(|view| view
            .documents
            .active()
            .unwrap()
            .buffer
            .as_ref()
            .unwrap()
            .serialize()),
        "upstream\n"
    );
}

#[gpui::test]
fn update_stopped_by_a_conflict_offers_resolve_and_opens_the_merge_view(cx: &mut TestAppContext) {
    let fixture = tracked();
    fixture.commit_file(FILE, "local\n");
    let mut h = Harness::new(fixture, cx);
    advance_remote(&h.fixture);
    h.action(ActionId::UpdateProject);
    h.drain();
    h.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.title, "Update stopped");
        assert!(
            dialog
                .buttons
                .iter()
                .any(|button| button.choice == Choice::ResolveConflicts)
        );
    });
    h.visual.simulate_keystrokes("enter");
    h.visual.run_until_parked();
    h.read(|view| {
        assert!(view.dialog.is_none());
        assert!(view.documents.active().unwrap().merge().is_some());
    });
}

fn stopped_update_fixture() -> (Fixture, PathBuf) {
    let fixture = tracked();
    let clean = "clean.rs";
    fixture.commit_file(clean, "base clean\n");
    fixture.git(&["push", "origin", "main"]);
    fixture.commit_file(FILE, "local\n");
    advance_remote(&fixture);
    let second = fixture.root.with_file_name("second");
    fs::write(second.join(clean), "upstream clean\n").unwrap();
    tempest_git::fixture::git(&second, &["commit", "-am", "Update clean file"]).unwrap();
    tempest_git::fixture::git(&second, &["push", "origin", "main"]).unwrap();

    let path = fixture.root.join(clean);
    fs::File::open(&path)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
        .unwrap();
    (fixture, path)
}

#[gpui::test]
fn an_update_that_stops_on_conflicts_reloads_other_clean_tabs(cx: &mut TestAppContext) {
    let (fixture, path) = stopped_update_fixture();
    let mut h = Harness::new(fixture, cx);
    h.update(|view, cx| view.open_document(path.clone(), cx));
    h.visual.run_until_parked();
    h.read(|view| {
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), "base clean\n");
    });
    h.action(ActionId::UpdateProject);
    h.drain();
    let disk = fs::read_to_string(&path).unwrap();
    assert_eq!(disk, "upstream clean\n");
    h.read(|view| {
        assert_eq!(view.dialog.as_ref().unwrap().title, "Update stopped");
        let doc = view.documents.active().unwrap();
        assert!(!doc.dirty);
        assert_eq!(doc.buffer.as_ref().unwrap().serialize(), disk);
    });
}

#[gpui::test]
fn an_update_that_stops_on_conflicts_preserves_composition(cx: &mut TestAppContext) {
    let (fixture, path) = stopped_update_fixture();
    let hook = fixture.sleeping_hook("test-held-fetch");
    let launcher = fixture.root.with_file_name("bin").join("git");
    let original = fs::read_to_string(&launcher).unwrap();
    fs::write(
        &launcher,
        original.replacen(
            "#!/bin/sh\n",
            r#"#!/bin/sh
for arg do
    if [ "$arg" = fetch ]; then
        .git/hooks/test-held-fetch || exit 1
        break
    fi
done
"#,
            1,
        ),
    )
    .unwrap();
    let mut h = Harness::new(fixture, cx);
    h.update(|view, cx| view.open_document(path.clone(), cx));
    h.visual.run_until_parked();
    h.action(ActionId::UpdateProject);
    let socket = hook.wait_until_running();

    h.mark("tiếng");
    h.read(|view| {
        assert!(!view.documents.active().unwrap().dirty);
        assert_eq!(view.composition().unwrap().text, "tiếng");
    });
    drop(socket);
    h.drain();
    assert_eq!(fs::read_to_string(path).unwrap(), "upstream clean\n");
    assert!(h.read(|view| view.dialog.as_ref().unwrap().title == "Update stopped"));
    h.visual.simulate_keystrokes("escape");
    h.visual.run_until_parked();
    h.read(|view| {
        assert!(view.dialog.is_none());
        assert_eq!(
            view.visible_snapshot().unwrap().0.serialize(),
            "tiếngbase clean\n"
        );
        assert_eq!(view.composition().unwrap().text, "tiếng");
    });
}

#[gpui::test]
fn update_blocked_by_local_changes_lists_the_paths(cx: &mut TestAppContext) {
    let mut h = Harness::new(tracked(), cx);
    let path = h.open_file();
    advance_remote(&h.fixture);
    h.edit("dirty\n");
    let before = h.fixture.git(&["rev-parse", "HEAD"]);
    h.action(ActionId::UpdateProject);
    h.drain();
    assert_eq!(fs::read_to_string(path).unwrap(), "dirty\n");
    assert_eq!(h.fixture.git(&["rev-parse", "HEAD"]), before);
    h.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.title, "Update blocked");
        assert!(dialog.body.lines().any(|line| line == FILE));
    });
}

#[gpui::test]
fn push_publishes_the_branch(cx: &mut TestAppContext) {
    let mut h = Harness::new(tracked(), cx);
    let tip = h.fixture.commit_file(FILE, "local\n");
    h.popup();
    h.select("Push");
    h.drain();
    let remote = h.fixture.root.with_file_name("remote.git");
    assert_eq!(
        tempest_git::fixture::git(&remote, &["rev-parse", "refs/heads/main"]).unwrap(),
        tip
    );
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Pushed to origin")
    );
}

#[gpui::test]
fn a_first_push_sets_the_upstream(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(FILE, "base\n");
    fixture.bare_remote();
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Push);
    h.drain();
    assert_eq!(
        h.fixture.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/main"
    );
}

#[gpui::test]
fn a_rejected_push_offers_update_project(cx: &mut TestAppContext) {
    let mut h = Harness::new(tracked(), cx);
    advance_remote(&h.fixture);
    h.action(ActionId::Push);
    h.drain();
    h.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.title, "Push rejected");
        assert!(
            dialog
                .buttons
                .iter()
                .any(|button| button.choice == Choice::UpdateProject)
        );
    });
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Project updated")
    );
}

#[gpui::test]
fn a_missing_remote_shows_gits_message(cx: &mut TestAppContext) {
    let fixture = tracked();
    fs::rename(
        fixture.root.with_file_name("remote.git"),
        fixture.root.with_file_name("offline.git"),
    )
    .unwrap();
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Fetch);
    h.drain();
    h.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        assert_eq!(dialog.title, "Fetch failed");
        assert!(dialog.body.contains("origin"));
        assert!(
            dialog
                .body
                .contains("does not appear to be a git repository")
        );
    });
}

#[gpui::test]
fn a_detached_head_names_the_reason(cx: &mut TestAppContext) {
    let fixture = tracked();
    fixture.git(&["switch", "--detach"]);
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Push);
    h.drain();
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("HEAD is detached")
    }));
}

#[gpui::test]
fn cancel_stops_a_held_push_and_reports_cancelled(cx: &mut TestAppContext) {
    let fixture = tracked();
    let before = fixture.git(&["rev-parse", "origin/main"]);
    fixture.commit_file(FILE, "local\n");
    let hook = fixture.sleeping_hook("pre-push");
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Push);
    let _socket = hook.wait_until_running();
    h.popup();
    assert_eq!(h.labels().first().unwrap(), "Cancel Push");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Push cancelled")
    );
    assert_eq!(h.fixture.git(&["rev-parse", "origin/main"]), before);
}

#[gpui::test]
fn progress_shows_the_latest_phase_in_the_status_bar(cx: &mut TestAppContext) {
    let fixture = tracked();
    fixture.commit_file(FILE, "local\n");
    let hook = fixture.sleeping_hook("pre-push");
    let script = fixture.root.join(".git/hooks/pre-push");
    let existing = fs::read_to_string(&script).unwrap();
    fs::write(&script, existing.replacen(
        "#!/bin/sh\n",
        "#!/bin/sh\nprintf 'Enumerating objects: 12%% (12/100)\\nReceiving objects: 42%% (42/100)\\n' >&2\n",
        1,
    )).unwrap();
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Push);
    let _socket = hook.wait_until_running();
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        h.visual.run_until_parked();
        if h.read(Foundation::vcs_status_text)
            .is_some_and(|text| text.contains("Receiving objects · 42%"))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            h.read(Foundation::vcs_status_text)
        );
        std::thread::yield_now();
    }
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Push · origin · Receiving objects · 42%")
    );
    assert!(h.visual.debug_bounds("vcs-sync-status").is_some());
    h.action(ActionId::CancelGitOperation);
    h.drain();
}

#[gpui::test]
fn a_second_operation_waits_for_the_first(cx: &mut TestAppContext) {
    let fixture = tracked();
    fixture.commit_file(FILE, "local\n");
    let hook = fixture.sleeping_hook("pre-push");
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Push);
    let _socket = hook.wait_until_running();
    h.update(|view, cx| view.start_vcs_sync(SyncOperation::Fetch, cx));
    assert_eq!(
        h.read(Foundation::vcs_sync_operation),
        Some(SyncOperation::Push)
    );
    h.action(ActionId::CancelGitOperation);
    h.drain();
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Push cancelled")
    );
    h.action(ActionId::Fetch);
    h.drain();
    assert_eq!(
        h.read(Foundation::vcs_status_text).as_deref(),
        Some("Fetch complete")
    );
}

#[gpui::test]
fn sync_actions_are_disabled_while_busy(cx: &mut TestAppContext) {
    let fixture = tracked();
    fixture.commit_file(FILE, "local\n");
    let hook = fixture.sleeping_hook("pre-push");
    let mut h = Harness::new(fixture, cx);
    h.action(ActionId::Push);
    let _socket = hook.wait_until_running();
    h.read(|view| {
        let context = view.action_context();
        for id in [ActionId::UpdateProject, ActionId::Fetch, ActionId::Push] {
            assert!(!id.spec().enabled(&context, true));
        }
        assert!(ActionId::CancelGitOperation.spec().enabled(&context, true));
    });
    h.popup();
    assert_eq!(
        &h.items()[..5],
        [
            ("Cancel Push".into(), true),
            ("New Branch…".into(), true),
            ("Update Project".into(), false),
            ("Push".into(), false),
            ("Fetch".into(), false),
        ]
    );
    h.visual.simulate_keystrokes("enter");
    h.drain();
}

#[gpui::test]
fn tab_while_composing_in_the_branch_search_keeps_the_text_and_checks_nothing_out(
    cx: &mut TestAppContext,
) {
    let fixture = branches();
    fixture.git(&["branch", "tiếng"]);
    let mut h = Harness::new(fixture, cx);
    h.popup();
    h.mark("tiếng");
    h.visual.simulate_keystrokes("tab");
    h.drain();
    assert_eq!(h.current(), "main");
    assert!(h.read(|view| {
        view.line_input
            .as_ref()
            .is_none_or(|input| input.text() == "tiếng")
    }));
}

#[gpui::test]
fn escape_while_composing_in_the_branch_search_checks_nothing_out(cx: &mut TestAppContext) {
    let fixture = branches();
    fixture.git(&["branch", "tiếng"]);
    let mut h = Harness::new(fixture, cx);
    h.popup();
    h.mark("tiếng");
    h.visual.simulate_keystrokes("escape");
    h.drain();
    assert_eq!(h.current(), "main");
    assert!(h.read(|view| {
        view.line_input
            .as_ref()
            .is_none_or(|input| input.composition().is_none())
    }));
}

#[gpui::test]
fn tab_while_composing_in_the_branch_name_keeps_the_text_and_creates_no_branch(
    cx: &mut TestAppContext,
) {
    let mut h = Harness::new(branches(), cx);
    h.action(ActionId::NewBranch);
    h.mark("tiếng");
    h.visual.simulate_keystrokes("tab");
    h.drain();
    assert!(h.fixture.git(&["branch", "--list", "tiếng"]).is_empty());
    assert_eq!(h.current(), "main");
    assert!(h.read(|view| {
        view.line_input
            .as_ref()
            .is_none_or(|input| input.text() == "tiếng")
    }));
}

#[gpui::test]
fn a_held_index_lock_stops_the_checkout_with_a_clear_message(cx: &mut TestAppContext) {
    let mut h = Harness::new(branches(), cx);
    let path = h.open_file();
    let lock = h.fixture.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    h.popup();
    h.select("local-topic");
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert!(lock.is_file());
    fs::remove_file(&lock).unwrap();
    assert_eq!(h.current(), "main");
    assert_eq!(fs::read_to_string(path).unwrap(), "main\n");
    assert!(h.read(|view| {
        let shown = view.dialog.as_ref().map(|dialog| dialog.body.clone());
        let line = view.git.state.result_line.clone();
        shown
            .into_iter()
            .chain(line)
            .any(|text| text.contains("Another Git command is using the repository"))
    }));
}
