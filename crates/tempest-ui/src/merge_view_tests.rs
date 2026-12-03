use gpui::{
    AppContext as _, Entity, EntityInputHandler as _, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, div, point, relative,
};
use tempest_text::SelectionSet;

use std::{fs, path::PathBuf};

use crate::{
    actions,
    git::GitSession,
    git_gutter_tests::click,
    git_test_support::{Fixture, WATCH_SETUP_TIMEOUT},
    state::{
        dialog::Choice,
        documents::Document,
        merge::{Choice as ChunkChoice, PaneSide, Side},
    },
};
use tempest_text::{Change, EditKind, Transaction};

const NAME: &str = "a.ts";

fn two_conflicts(gap: usize) -> Fixture {
    let fixture = Fixture::new();
    fixture.git(&["config", "merge.conflictStyle", "diff3"]);
    let common = "// unchanged context\n".repeat(gap);
    fixture.commit_file(NAME, &format!("base one\n{common}base two\n"));
    fixture.git(&["switch", "-c", "other"]);
    fixture.commit_file(NAME, &format!("theirs one\n{common}theirs two\n"));
    fixture.git(&["switch", "main"]);
    fixture.commit_file(NAME, &format!("ours one\nours extra\n{common}ours two\n"));
    start_conflict(&fixture);
    fixture
}

fn start_conflict(fixture: &Fixture) {
    assert!(tempest_git::fixture::git(&fixture.root, &["merge", "other"]).is_err());
    assert!(
        !fixture
            .git(&["ls-files", "--unmerged", "--", NAME])
            .is_empty()
    );
}

struct Harness {
    fixture: Fixture,
    owner: Entity<Foundation>,
    visual: VisualTestContext,
}

impl Harness {
    fn new(cx: &mut TestAppContext, fixture: Fixture, open: bool) -> Self {
        cx.executor().allow_parking();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let git_dir = tempest_git::discover(&fixture.root).unwrap().git_dir;
        let started = GitSession::start(fixture.open(), &git_dir, &fixture.support, false).unwrap();
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.install_git_session(started, cx);
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let visual = VisualTestContext::from_window(window.into(), cx);
        owner.read_with(&visual, |view, _| {
            view.git
                .session
                .as_ref()
                .unwrap()
                .watch_ready
                .recv_timeout(WATCH_SETUP_TIMEOUT)
                .unwrap();
        });
        let mut harness = Self {
            fixture,
            owner,
            visual,
        };
        harness.drain();
        if open {
            let path = harness.path();
            harness.update(|view, cx| view.open_document(path, cx));
            harness.visual.run_until_parked();
        }
        harness
    }

    fn path(&self) -> PathBuf {
        self.fixture.root.join(NAME)
    }

    fn update<R>(
        &mut self,
        f: impl FnOnce(&mut Foundation, &mut gpui::Context<Foundation>) -> R,
    ) -> R {
        self.owner.update(&mut self.visual, f)
    }

    fn read<R>(&self, f: impl FnOnce(&Foundation) -> R) -> R {
        self.owner.read_with(&self.visual, |view, _| f(view))
    }

    fn doc<R>(&self, f: impl FnOnce(&Document) -> R) -> R {
        self.read(|view| f(view.documents.active().unwrap()))
    }

    fn result(&self) -> String {
        self.doc(|doc| doc.buffer.as_ref().unwrap().serialize())
    }

    fn drain(&mut self) {
        self.visual.run_until_parked();
        self.read(|view| view.git.session.as_ref().unwrap().drain());
        self.visual.run_until_parked();
    }

    fn refresh(&mut self) {
        self.read(|view| view.request_git_status());
        self.drain();
    }

    fn choose(&mut self, index: usize, choice: ChunkChoice) {
        self.update(|view, cx| view.choose_merge_chunk(index, choice, cx));
        self.visual.run_until_parked();
    }

    fn resolve_all(&mut self) {
        self.choose(0, ChunkChoice::Accept(PaneSide::Left));
        self.choose(1, ChunkChoice::Accept(PaneSide::Right));
    }

    fn paint(&mut self) {
        self.visual.update(|window, app| {
            window.refresh();
            window.draw(app).clear(app);
        });
    }

    fn click(&mut self, id: &'static str) {
        self.paint();
        let position = self
            .visual
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("missing {id}"))
            .center();
        click(&mut self.visual, position);
    }

    fn type_text(&mut self, text: &str) {
        self.update(|view, cx| {
            let selection = view.documents.active().unwrap().selections.clone();
            let at = selection.selections[0].head;
            view.apply_editor_transaction(
                Transaction::new(
                    vec![Change::new(at..at, text)],
                    selection,
                    SelectionSet::caret(at + text.len()),
                ),
                EditKind::Typing,
                cx,
            );
        });
    }

    fn mark_telex(&mut self) {
        let owner = self.owner.clone();
        self.visual.update(|window, app| {
            owner.update(app, |view, cx| {
                view.focus_editor(window, cx);
                view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            });
        });
        self.visual.run_until_parked();
    }
}

#[gpui::test]
fn a_conflicted_file_opens_three_panes(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 2);
    assert!(h.result().starts_with("base one\n"));
    h.paint();
    let ours = h.visual.debug_bounds("merge-ours").unwrap();
    let result = h.visual.debug_bounds("merge-result").unwrap();
    let theirs = h.visual.debug_bounds("merge-theirs").unwrap();
    assert!(ours.right() < result.left());
    assert!(result.right() < theirs.left());
    assert_eq!(h.read(|view| view.input.bounds.unwrap().1), result);
}

#[gpui::test]
fn lens_rows_at_the_top_align_merge_sides_with_the_result_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(60), true);
    let line = 8;
    h.update(|view, cx| {
        let pane = view.documents.groups.focused();
        let doc = view
            .documents
            .get_mut(view.documents.active.unwrap())
            .unwrap();
        doc.set_view_lens_lines(pane, vec![line]);
        cx.notify();
    });
    h.paint();
    let (height, padding) = h.owner.read_with(&h.visual, |_, cx| {
        let scales = &cx.global::<ThemeAdapter>().scales;
        (scales.typography.code_md.line, scales.space.step_1)
    });
    h.update(|view, cx| view.scroll_editor(0., (line as f32 + 0.25) * height, cx));
    h.paint();
    for (side, row) in [
        ("merge-ours", "merge-ours-row-9"),
        ("merge-theirs", "merge-theirs-row-8"),
    ] {
        let pane = h.visual.debug_bounds(side).unwrap();
        let text = h.visual.debug_bounds(row).unwrap();
        assert_eq!(text.top() - pane.top(), length(padding + 0.75 * height));
    }
}

#[gpui::test]
fn accept_left_right_and_both_edit_the_result(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.click("merge-accept-left-0");
    assert!(h.result().starts_with("ours one\nours extra\n"));
    h.click("merge-accept-right-0");
    assert!(h.result().starts_with("ours one\nours extra\ntheirs one\n"));
    h.choose(1, ChunkChoice::Both);
    assert!(h.result().ends_with("ours two\ntheirs two\n"));
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 0);
}

#[gpui::test]
fn ignore_leaves_the_result_and_counts_the_side(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = h.result();
    h.click("merge-ignore-left-0");
    assert_eq!(h.result(), before);
    assert_eq!(
        h.doc(|doc| doc.merge().unwrap().chunks[0].side(PaneSide::Left)),
        Side::Ignored
    );
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 2);
    h.click("merge-ignore-right-0");
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 1);
    assert_eq!(h.result(), before);
}

#[gpui::test]
fn an_accept_is_undone_with_undo(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = h.result();
    h.choose(0, ChunkChoice::Accept(PaneSide::Left));
    h.visual.simulate_keystrokes("cmd-z");
    assert_eq!(h.result(), before);
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 2);
    h.visual.simulate_keystrokes("cmd-shift-z");
    assert!(h.result().starts_with("ours one\n"));
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 1);
}

#[gpui::test]
fn typing_telex_in_the_result_marks_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = h.result();
    h.mark_telex();
    assert_eq!(h.result(), before);
    assert!(h.read(|view| view.composition().unwrap().text == "tiếng"));
    assert!(h.read(|view| {
        view.editor_snapshot()
            .unwrap()
            .0
            .to_string()
            .starts_with("tiếng")
    }));
}

#[gpui::test]
fn enter_while_composing_in_the_result_commits_the_mark_only(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = h.result();
    let disk = fs::read(h.path()).unwrap();
    h.mark_telex();
    h.visual.simulate_keystrokes("enter");
    assert_eq!(h.result(), format!("tiếng{before}"));
    assert!(h.read(|view| view.composition().is_none() && view.dialog.is_none()));
    assert_eq!(fs::read(h.path()).unwrap(), disk);
    assert!(!h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
}

#[gpui::test]
fn mark_resolved_writes_the_result_and_stages_it(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.resolve_all();
    let result = h.result();
    h.click("merge-resolve");
    h.drain();
    assert_eq!(fs::read_to_string(h.path()).unwrap(), result);
    assert_eq!(
        h.fixture.git(&["show", ":a.ts"]),
        result.trim_end_matches('\n')
    );
    assert!(h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
}

#[gpui::test]
fn the_tab_is_a_clean_text_tab_afterwards(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let id = h.doc(|doc| doc.id);
    h.resolve_all();
    h.click("merge-resolve");
    h.drain();
    h.doc(|doc| {
        assert_eq!(doc.id, id);
        assert!(!doc.dirty && doc.view.is_none() && doc.file.is_some());
        assert!(!doc.history.can_undo());
    });
    assert!(h.read(|view| view.dialog.is_none()));
}

#[gpui::test]
fn mark_resolved_with_pending_chunks_asks_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = fs::read(h.path()).unwrap();
    h.click("merge-resolve");
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .buttons
            .iter()
            .any(|button| button.choice == Choice::MarkResolved)
    }));
    assert_eq!(fs::read(h.path()).unwrap(), before);
    h.update(|view, cx| view.respond_dialog(Choice::Cancel, cx));
    h.click("merge-resolve");
    h.update(|view, cx| view.respond_dialog(Choice::MarkResolved, cx));
    h.drain();
    assert!(h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
}

#[gpui::test]
fn cmd_d_on_the_mark_resolved_prompt_keeps_the_merge_tab(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.choose(0, ChunkChoice::Accept(PaneSide::Left));
    let unresolved = h.doc(|doc| doc.merge().unwrap().unresolved());
    assert_eq!(unresolved, 1);
    let before = fs::read(h.path()).unwrap();
    h.click("merge-resolve");
    assert!(h.read(|view| view.dialog.is_some()));
    h.visual.simulate_keystrokes("cmd-d");
    h.visual.run_until_parked();
    assert_eq!(
        h.read(|view| view
            .documents
            .active()
            .and_then(Document::merge)
            .map(|merge| merge.unresolved())),
        Some(unresolved)
    );
    assert_eq!(fs::read(h.path()).unwrap(), before);
}

#[gpui::test]
fn enter_on_the_focused_mark_resolved_button_stages_the_result(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.click("merge-resolve");
    h.visual.simulate_keystrokes("tab");
    assert!(h.read(|view| {
        let dialog = view.dialog.as_ref().unwrap();
        dialog.buttons[dialog.focused].choice == Choice::MarkResolved
    }));
    h.visual.simulate_keystrokes("enter");
    h.drain();
    assert!(h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
}

#[gpui::test]
fn a_merge_aborted_outside_refuses_and_leaves_the_file(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.click("merge-resolve");
    let fixture = &h.fixture;
    h.owner.update(&mut h.visual, |view, cx| {
        fixture.git(&["merge", "--abort"]);
        view.respond_dialog(Choice::MarkResolved, cx);
    });
    h.drain();
    assert!(h.read(|view| {
        view.git
            .state
            .result_line
            .as_deref()
            .unwrap()
            .contains("changed outside")
    }));
    assert!(
        fs::read_to_string(h.path())
            .unwrap()
            .starts_with("ours one\nours extra\n")
    );
    assert_eq!(h.fixture.git(&["diff", "--cached", "--", NAME]), "");
}

#[gpui::test]
fn scrolling_the_result_moves_both_sides_to_the_mapped_rows(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(200), true);
    h.paint();
    h.update(|view, cx| {
        let line = cx.global::<ThemeAdapter>().scales.typography.code_md.line;
        view.scroll_editor(0., 50. * line, cx);
    });
    h.visual.run_until_parked();
    h.paint();
    assert!(h.visual.debug_bounds("merge-ours-row-51").is_some());
    assert!(h.visual.debug_bounds("merge-theirs-row-50").is_some());
    assert!(h.visual.debug_bounds("merge-ours-row-50").is_none());
    assert!(h.visual.debug_bounds("merge-theirs-row-49").is_none());
}

#[gpui::test]
fn next_and_previous_move_between_conflicts(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(200), true);
    let second = h.doc(|doc| doc.merge().unwrap().chunks[1].range().start);
    h.visual.simulate_keystrokes("f7");
    assert_eq!(h.doc(|doc| doc.selections.selections[0].head), second);
    h.visual.simulate_keystrokes("shift-f7");
    assert_eq!(h.doc(|doc| doc.selections.selections[0].head), 0);
}

#[gpui::test]
fn a_dirty_text_tab_is_not_replaced(cx: &mut TestAppContext) {
    let fixture = two_conflicts(16);
    fixture.git(&["merge", "--abort"]);
    let mut h = Harness::new(cx, fixture, true);
    h.type_text("dirty ");
    start_conflict(&h.fixture);
    h.refresh();
    let path = h.path();
    h.update(|view, cx| view.open_document(path, cx));
    h.visual.run_until_parked();
    assert!(h.result().starts_with("dirty ours"));
    assert!(h.doc(|doc| doc.dirty && doc.view.is_none()));
    assert_eq!(h.read(|view| view.documents.tabs.len()), 1);
}

#[gpui::test]
fn both_added_offers_whole_file_sides(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("keep", "common\n");
    fixture.git(&["switch", "-c", "other"]);
    fixture.commit_file(NAME, "their file\n");
    fixture.git(&["switch", "main"]);
    fixture.commit_file(NAME, "our file\n");
    start_conflict(&fixture);
    let mut h = Harness::new(cx, fixture, true);
    assert!(h.doc(|doc| doc.merge().unwrap().whole_file.is_some()));
    h.paint();
    assert!(h.visual.debug_bounds("merge-accept-left").is_some());
    h.click("merge-accept-right");
    assert_eq!(h.result(), "their file\n");
    h.click("merge-resolve");
    h.drain();
    assert_eq!(h.fixture.git(&["show", ":a.ts"]), "their file");
}

#[gpui::test]
fn a_whole_file_resolution_stages_the_original_binary_bytes(cx: &mut TestAppContext) {
    use std::path::Path;
    use tempest_git::Revision;

    let fixture = Fixture::new();
    let path = fixture.root.join(NAME);
    let stage = |bytes: &[u8], message| {
        fs::write(&path, bytes).unwrap();
        fixture.git(&["add", "--", NAME]);
        fixture.git(&["commit", "-m", message]);
    };
    stage(b"\0base", "base");
    fixture.git(&["switch", "-c", "other"]);
    let theirs = b"\0\xffincoming";
    stage(theirs, "incoming");
    fixture.git(&["switch", "main"]);
    stage(b"\0ours", "ours");
    start_conflict(&fixture);
    let mut h = Harness::new(cx, fixture, true);
    h.click("merge-accept-right");
    h.visual.simulate_keystrokes("cmd-z");
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 1);
    h.visual.simulate_keystrokes("cmd-shift-z");
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 0);
    h.click("merge-resolve");
    h.drain();
    assert_eq!(fs::read(h.path()).unwrap(), theirs);
    assert_eq!(
        h.fixture
            .open()
            .read_blob(Revision::Index, Path::new(NAME))
            .unwrap()
            .unwrap(),
        theirs
    );
    assert!(h.doc(|doc| doc.view.is_none() && !doc.dirty && doc.read_only_reason.is_some()));
}

#[gpui::test]
fn a_delete_conflict_shows_the_terminal_notice(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file(NAME, "base\n");
    fixture.git(&["switch", "-c", "other"]);
    fixture.git(&["rm", NAME]);
    fixture.git(&["commit", "-m", "Delete the file"]);
    fixture.git(&["switch", "main"]);
    fixture.commit_file(NAME, "ours\n");
    start_conflict(&fixture);
    let h = Harness::new(cx, fixture, true);
    assert!(h.doc(|doc| doc.view.is_none()));
    assert_eq!(
        h.read(|view| view.dialog.as_ref().unwrap().body.clone()),
        "Resolve this conflict in the terminal"
    );
}

#[gpui::test]
fn edit_as_text_keeps_the_buffer(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.type_text("my edit ");
    let result = h.result();
    h.click("merge-edit-text");
    assert_eq!(h.result(), result);
    assert!(h.doc(|doc| doc.dirty && doc.view.is_none()));
}

#[gpui::test]
fn hand_resolved_regions_on_disk_seed_the_view(cx: &mut TestAppContext) {
    let fixture = two_conflicts(16);
    let path = fixture.root.join(NAME);
    let disk = fs::read_to_string(&path).unwrap();
    let (_, remaining) = disk.split_once(">>>>>>> other\n").unwrap();
    fs::write(&path, format!("hand resolution\n{remaining}")).unwrap();
    let mut h = Harness::new(cx, fixture, true);
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 1);
    assert!(h.result().starts_with("hand resolution\n"));
    h.choose(0, ChunkChoice::Accept(PaneSide::Right));
    h.click("merge-resolve");
    h.drain();
    assert!(
        fs::read_to_string(&path)
            .unwrap()
            .starts_with("hand resolution\n")
    );
}

#[gpui::test]
fn a_file_with_no_markers_opens_as_text_with_a_notice(cx: &mut TestAppContext) {
    let fixture = two_conflicts(16);
    fs::write(fixture.root.join(NAME), "finished on disk\n").unwrap();
    let h = Harness::new(cx, fixture, true);
    assert!(h.doc(|doc| doc.view.is_none() && !doc.dirty));
    assert_eq!(h.result(), "finished on disk\n");
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("No conflict markers")
    }));
}

#[gpui::test]
fn edit_as_text_shows_the_markers_on_disk(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let disk = fs::read_to_string(h.path()).unwrap();
    h.resolve_all();
    h.click("merge-edit-text");
    h.visual.run_until_parked();
    assert!(h.doc(|doc| !doc.dirty && doc.view.is_none()));
    assert_eq!(h.result(), disk);
    assert!(h.result().contains("<<<<<<< HEAD"));
}

#[gpui::test]
fn save_in_a_merge_tab_is_refused(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), false);
    let other = h.fixture.root.join("notes.txt");
    fs::write(&other, "independent document\n").unwrap();
    h.update(|view, cx| view.open_document(other.clone(), cx));
    h.visual.run_until_parked();
    h.type_text("also dirty ");
    let path = h.path();
    h.update(|view, cx| view.open_document(path, cx));
    h.visual.run_until_parked();
    let disk = fs::read(h.path()).unwrap();
    let index = h.fixture.git(&["ls-files", "-u", "--", NAME]);
    h.type_text("must stay in memory");
    for stroke in ["cmd-s", "cmd-alt-s"] {
        h.visual.simulate_keystrokes(stroke);
        assert_eq!(
            h.read(|view| view.dialog.as_ref().unwrap().body.clone()),
            "Use Mark Resolved or Edit as Text",
        );
        h.update(|view, cx| view.respond_dialog(Choice::Ok, cx));
        assert_eq!(fs::read(h.path()).unwrap(), disk);
        assert_eq!(h.fixture.git(&["ls-files", "-u", "--", NAME]), index);
        assert_eq!(
            fs::read_to_string(&other).unwrap(),
            "independent document\n"
        );
        assert!(h.doc(|doc| doc.dirty && doc.merge().is_some()));
    }
}

#[gpui::test]
fn trashing_a_merge_tab_requires_edit_as_text_first(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let path = h.path();
    let before = fs::read(&path).unwrap();
    let root = h.fixture.root.clone();
    h.update(|view, cx| {
        view.canonical_file_operation_root = Some(root);
        view.request_trash(path.clone(), cx);
    });
    h.visual.run_until_parked();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(
        h.read(|view| view.dialog.as_ref().unwrap().body.clone()),
        "Use Mark Resolved or Edit as Text"
    );
    assert!(h.doc(|doc| doc.merge().is_some()));
}

#[gpui::test]
fn an_external_worktree_edit_refuses_mark_resolved_with_unchanged_stages(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.resolve_all();
    let before = h.fixture.git(&["ls-files", "-u", "--", NAME]);
    let external = "a resolution saved outside Tempest\n";
    fs::write(h.path(), external).unwrap();
    h.click("merge-resolve");
    h.drain();
    assert_eq!(fs::read_to_string(h.path()).unwrap(), external);
    assert_eq!(h.fixture.git(&["ls-files", "-u", "--", NAME]), before);
    assert!(h.doc(|doc| doc.dirty && doc.merge().is_some()));
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("changed outside")
    }));
}

#[gpui::test]
fn opening_a_conflicted_path_twice_focuses_the_merge_tab(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), false);
    h.visual
        .update(|window, cx| window.dispatch_action(Box::new(actions::ResolveConflicts), cx));
    h.visual.run_until_parked();
    let id = h.doc(|doc| doc.id);
    let path = h.path();
    h.update(|view, cx| view.open_document(path, cx));
    assert_eq!(h.doc(|doc| doc.id), id);
    assert_eq!(h.read(|view| view.documents.tabs.len()), 1);
    assert!(h.doc(|doc| doc.merge().is_some()));
}

#[gpui::test]
fn closing_an_edited_merge_tab_prompts(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.type_text("manual ");
    let id = h.doc(|doc| doc.id);
    h.update(|view, cx| view.close_document(id, cx));
    assert!(h.read(|view| view.documents.get(id).is_some()));
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .buttons
            .iter()
            .any(|button| button.choice == Choice::DontSave)
    }));
}

#[gpui::test]
fn a_merge_aborted_outside_turns_the_tab_into_a_text_tab_with_a_notice(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.fixture.git(&["merge", "--abort"]);
    h.refresh();
    assert!(h.doc(|doc| doc.view.is_none() && !doc.dirty));
    assert!(h.result().starts_with("ours one\n"));
    assert!(h.read(|view| {
        view.dialog
            .as_ref()
            .unwrap()
            .body
            .contains("changed outside")
    }));
}

#[gpui::test]
fn an_outside_abort_preserves_manually_edited_text(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.type_text("preserve ");
    let result = h.result();
    h.fixture.git(&["merge", "--abort"]);
    h.refresh();
    assert!(h.doc(|doc| doc.view.is_none() && doc.dirty));
    assert_eq!(h.result(), result);
    assert!(
        fs::read_to_string(h.path())
            .unwrap()
            .starts_with("ours one\n")
    );
}

use crate::{
    foundation::Foundation,
    state::theme::Appearance,
    theme_adapter::{ThemeAdapter, length},
};

struct NarrowEditor {
    owner: Entity<Foundation>,
}

impl Render for NarrowEditor {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let editor = self.owner.update(cx, |view, cx| view.editor(true, cx));
        div()
            .size_full()
            .flex()
            .child(div().w(relative(1. / 3.)).h_full())
            .child(div().w(relative(1. / 3.)).h_full().children(editor))
            .child(div().w(relative(1. / 3.)).h_full())
    }
}

#[gpui::test]
fn the_editor_lays_out_at_a_sub_width_inside_the_merge_view(cx: &mut TestAppContext) {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("conflicted.txt");
    std::fs::write(&path, "a line\nsecond row\n").unwrap();
    cx.update(|app| {
        gpui_component::init(app);
        crate::theme_adapter::register_fonts(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    let window = cx.add_window(|window, cx| {
        let owner = cx.new(|cx| {
            let mut view = Foundation::new(window, cx);
            view.open_document(path, cx);
            view
        });
        cx.observe(&owner, |_, _, cx| cx.notify()).detach();
        NarrowEditor { owner }
    });
    let root = window.root(cx).unwrap();
    let mut visual = VisualTestContext::from_window(window.into(), cx);
    let owner = root.read_with(&visual, |root, _| root.owner.clone());
    visual.run_until_parked();
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            let viewport = window.viewport_size();
            let area = view.input.bounds.expect("the embedded editor painted").1;
            assert!(f32::from(area.origin.x) > 0.);
            assert!((f32::from(area.size.width - viewport.width / 3.)).abs() <= 1.);
            assert!((f32::from(area.origin.x - viewport.width / 3.)).abs() <= 1.);
            let scales = &cx.global::<ThemeAdapter>().scales;
            let second =
                area.origin.y + length(scales.space.step_1 + 1.5 * scales.typography.code_md.line);
            assert_eq!(
                view.character_index_for_point(
                    point(area.origin.x + length(scales.space.step_1), second),
                    window,
                    cx
                ),
                Some("a line\n".len()),
                "the gutter uses the embedded pane's origin",
            );
            let start = "a line\nsec".len();
            view.documents.get_mut(1).unwrap().selections = SelectionSet::caret(start);
            view.focus_editor(window, cx);
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            let range = start..start + "tiếng".encode_utf16().count();
            assert_eq!(view.marked_text_range(window, cx), Some(range.clone()));
            let rect = view.bounds_for_range(range, area, window, cx).unwrap();
            assert!(rect.origin.x > area.origin.x);
            assert!(rect.right() < area.right());
            let inside = point(rect.origin.x + length(1.), second);
            assert_eq!(
                view.character_index_for_point(inside, window, cx),
                Some(start)
            );
        });
    });
}

#[gpui::test]
fn escape_while_composing_in_the_result_changes_nothing(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = h.result();
    let disk = fs::read(h.path()).unwrap();
    h.mark_telex();
    h.visual.simulate_keystrokes("escape");
    h.visual.run_until_parked();
    assert_eq!(h.result(), before);
    assert!(h.read(|view| view.dialog.is_none()));
    assert!(h.doc(|doc| doc.merge().is_some()));
    assert_eq!(h.doc(|doc| doc.merge().unwrap().unresolved()), 2);
    assert_eq!(fs::read(h.path()).unwrap(), disk);
    assert!(!h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
}

#[gpui::test]
fn tab_while_composing_in_the_result_commits_the_mark_only(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    let before = h.result();
    let disk = fs::read(h.path()).unwrap();
    h.mark_telex();
    h.visual.simulate_keystrokes("tab");
    h.visual.run_until_parked();
    assert_eq!(h.result(), format!("tiếng{before}"));
    assert!(h.read(|view| view.composition().is_none() && view.dialog.is_none()));
    assert!(h.doc(|doc| doc.merge().is_some()));
    assert_eq!(fs::read(h.path()).unwrap(), disk);
    assert!(!h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
}

#[gpui::test]
fn mark_resolved_with_a_held_index_lock_keeps_the_conflict_and_the_file(cx: &mut TestAppContext) {
    let mut h = Harness::new(cx, two_conflicts(16), true);
    h.resolve_all();
    let resolved = h.result();
    let disk = fs::read(h.path()).unwrap();
    let lock = h.fixture.root.join(".git/index.lock");
    fs::write(&lock, "").unwrap();
    h.click("merge-resolve");
    h.drain();
    assert_eq!(fs::read(h.path()).unwrap(), disk);
    assert!(!h.fixture.git(&["ls-files", "-u", "--", NAME]).is_empty());
    assert!(lock.is_file());
    assert!(h.read(|view| view.git.state.result_line.is_some()));
    assert!(h.doc(|doc| doc.merge().is_some()));
    assert_eq!(h.result(), resolved);
}
