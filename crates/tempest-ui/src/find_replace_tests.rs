use super::*;

impl Workbench {
    fn replace_search(&mut self, pattern: &str, replacement: &str, regex: bool, masks: &str) {
        self.update(|view, window, cx| {
            view.begin_text_find(
                TextQuery {
                    pattern: pattern.into(),
                    replace: Some(replacement.into()),
                    masks: masks.into(),
                    options: tempest_text::SearchOptions {
                        regex,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                window,
                cx,
            );
            view.start_text_find(cx);
        });
        self.finished();
    }

    fn replacements(&self) -> Vec<String> {
        self.read(|view, _| {
            view.find_window
                .window
                .active()
                .unwrap()
                .tree
                .files()
                .flat_map(|file| &file.occurrences)
                .map(|hit| hit.replacement.as_deref().unwrap().to_owned())
                .collect()
        })
    }
}

#[gpui::test]
fn replace_in_project_does_not_run_when_its_scope_is_deleted(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.replace_search("needle", "new", false, "");
    work.choose_scope("Source");
    work.finished();
    work.install_scopes(&[], &[]);
    work.scope_error("Scope 'Source' no longer exists");
    work.read(|view, _| assert!(!view.find_replace_all_ready()));
    assert_eq!(
        fs::read_to_string(work.root.path().join("src/a.ts")).unwrap(),
        "needle"
    );
}

#[gpui::test]
fn replace_in_project_does_not_run_when_its_scope_becomes_invalid(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.replace_search("needle", "new", false, "");
    work.choose_scope("Source");
    work.finished();
    work.install_scopes(&[("Source", "src/** && (")], &[]);
    work.scope_error("Scope 'Source' has an invalid pattern");
    work.read(|view, _| assert!(!view.find_replace_all_ready()));
    assert_eq!(work.disk("src/a.ts"), "needle");
}

#[gpui::test]
fn replace_all_writes_only_files_in_the_scope(cx: &mut TestAppContext) {
    let mut work = Workbench::open(
        cx,
        &[
            ("src/a.ts", "needle"),
            ("src/a.spec.ts", "needle"),
            ("lib/b.ts", "needle"),
        ],
    );
    let _history = work.with_history();
    work.install_scopes(&[("Source", "src/** && !*.spec.ts")], &[]);
    work.replace_search("needle", "new", false, "");
    work.choose_scope("Source");
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("src/a.ts"), "new");
    assert_eq!(work.disk("src/a.spec.ts"), "needle");
    assert_eq!(work.disk("lib/b.ts"), "needle");
}

#[gpui::test]
fn replace_all_after_a_scope_rename_uses_the_renamed_scope(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle"), ("lib/b.ts", "needle")]);
    let _history = work.with_history();
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.replace_search("needle", "new", false, "");
    work.choose_scope("Source");
    work.finished();
    work.install_scopes(&[("Code", "src/**")], &[("Source".into(), "Code".into())]);
    assert_eq!(work.scope(), Some(ScopeRef::User("Code".into())));
    work.update(|view, _, cx| view.start_text_find(cx));
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("src/a.ts"), "new");
    assert_eq!(work.disk("lib/b.ts"), "needle");
}

#[gpui::test]
fn replace_in_project_previews_only_files_in_the_scope(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle"), ("lib/b.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.replace_search("needle", "new", false, "");
    work.choose_scope("Source");
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
    assert_eq!(work.replacements(), ["new"]);
}

#[gpui::test]
fn visual_review_replace_preview_selection_fills_the_tree_width(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.replace_search("needle", "replacement", false, "");
    work.click("find-result-1");
    assert_full_width_selection(&mut work.visual, "find-result-1");
}

#[gpui::test]
fn cmd_shift_r_shows_the_replace_row_and_focuses_the_query(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    work.keys("cmd-shift-r");
    assert!(work.visual.debug_bounds("find-replace-row").is_some());
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Query));
    work.keys("tab");
    assert!(work.visual.debug_bounds("find-replacement").is_some());
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Replace));
}

#[gpui::test]
fn typing_a_literal_replacement_previews_every_occurrence_verbatim(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle needle"), ("b.txt", "needle")]);
    work.keys("cmd-shift-r");
    work.input("needle");
    work.keys("tab");
    work.input("$1");
    work.finished();
    assert_eq!(work.replacements(), ["$1"; 3]);
}

#[gpui::test]
fn regex_replacements_expand_numbered_named_groups_and_literal_dollars(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "item-1 item-2")]);
    work.replace_search(r"(?<name>item)-(\d)", "$2-${name}-$$", true, "");
    assert_eq!(work.replacements(), ["1-item-$", "2-item-$"]);
}

#[gpui::test]
fn an_unknown_group_is_reported_in_the_header(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    work.replace_search("(needle)", "$1", true, "");
    work.keys("tab cmd-a");
    work.input("$9");
    work.until(|view| {
        matches!(
            view.find_window.window.active().unwrap().run.status,
            Status::Failed(_)
        )
    });
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert!(
            session
                .header
                .error
                .as_deref()
                .is_some_and(|message| message.contains('9'))
        );
        assert!(
            session.tree.files().next().unwrap().occurrences[0]
                .replacement
                .is_none()
        );
    });
}

#[gpui::test]
fn an_empty_replacement_previews_a_deletion_and_find_returns_to_plain_results(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    work.replace_search("needle", "other", false, "");
    work.keys("tab cmd-a backspace");
    work.finished();
    assert_eq!(work.replacements(), [""]);
    work.keys("cmd-shift-f");
    work.finished();
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert!(!session.header.replace_shown);
        assert!(
            session.tree.files().next().unwrap().occurrences[0]
                .replacement
                .is_none()
        );
    });
}

#[gpui::test]
fn masks_and_exclusions_apply_to_the_preview(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle needle"), ("b.spec.ts", "needle")]);
    work.replace_search("needle", "updated", false, "*.ts,!*.spec.ts");
    assert_eq!(work.paths(), ["a.ts"]);
    work.update(|view, window, cx| {
        view.focus_find_window(Focus::Tree, window, cx);
        view.select_find_row(1, cx);
    });
    work.until(|view| {
        view.find_window
            .preview
            .source
            .as_ref()
            .is_some_and(Result::is_ok)
    });
    assert!(work.visual.debug_bounds("find-preview-change").is_some());
    work.keys("backspace");
    assert!(work.visual.debug_bounds("find-preview-change").is_none());
    work.keys("down");
    work.until(|view| {
        view.find_window
            .preview
            .source
            .as_ref()
            .is_some_and(Result::is_ok)
    });
    assert!(work.visual.debug_bounds("find-preview-change").is_some());
}

#[gpui::test]
fn a_long_replacement_is_cut_with_an_ellipsis(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    let replacement = "a".repeat(1024);
    work.replace_search("needle", &replacement, false, "");
    let previews = work.replacements();
    assert!(previews[0].ends_with('…'));
    assert!(previews[0].len() < replacement.len());
}

#[gpui::test]
fn editing_the_replacement_keeps_the_scroll_position_and_the_selected_row(cx: &mut TestAppContext) {
    let text = "needle\n".repeat(80);
    let mut work = Workbench::open(cx, &[("a.txt", &text)]);
    work.replace_search("needle", "before", false, "");
    work.update(|view, window, cx| {
        view.select_find_row(40, cx);
        view.focus_find_window(Focus::Replace, window, cx);
    });
    let position = |view: &Foundation, _: &App| {
        (
            view.find_window.window.active().unwrap().selected.clone(),
            view.find_window.scroll.0.borrow().base_handle.offset(),
        )
    };
    let before = work.read(position);
    assert!(before.0.is_some() && before.1.y < gpui::Pixels::ZERO);
    work.keys("cmd-a");
    work.input("after");
    assert_eq!(work.read(position), before);
    work.finished();
    assert_eq!(work.read(position), before);
    assert_eq!(work.replacements(), vec!["after"; 80]);
}

fn marked_replacement(cx: &mut TestAppContext) -> Workbench {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    work.replace_search("needle", "", false, "");
    work.keys("tab");
    work.mark();
    work
}

#[gpui::test]
fn replace_field_marks_telex_text(cx: &mut TestAppContext) {
    let mut work = marked_replacement(cx);
    work.read(|view, _| {
        let input = view.text_target().unwrap();
        assert!(input.buffer.is_empty());
        assert_eq!(input.text(), "tiếng");
    });
    work.finished();
    assert_eq!(work.replacements(), ["tiếng"]);
}

fn finish_replacement_mark(cx: &mut TestAppContext, key: &str, expected: &str) {
    let mut work = marked_replacement(cx);
    let epoch = work.read(|view, _| view.find_window.window.active().unwrap().run.epoch);
    work.keys(key);
    work.read(|view, _| {
        assert!(view.find_window_focused());
        assert_eq!(view.find_window.focus, Focus::Replace);
        let input = view.text_target().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.buffer.serialize(), expected);
        assert_eq!(view.find_window.window.active().unwrap().run.epoch, epoch);
    });
    assert_eq!(
        fs::read_to_string(work.root.path().join("a.txt")).unwrap(),
        "needle"
    );
}

#[gpui::test]
fn enter_while_composing_in_the_replace_field_commits_and_replaces_nothing(
    cx: &mut TestAppContext,
) {
    finish_replacement_mark(cx, "enter", "tiếng");
}

#[gpui::test]
fn escape_while_composing_in_the_replace_field_cancels_and_keeps_find_open(
    cx: &mut TestAppContext,
) {
    finish_replacement_mark(cx, "escape", "");
}

#[gpui::test]
fn tab_while_composing_in_the_replace_field_commits_without_moving(cx: &mut TestAppContext) {
    finish_replacement_mark(cx, "tab", "tiếng");
}

#[gpui::test]
fn the_candidate_window_sits_under_the_replace_field(cx: &mut TestAppContext) {
    let mut work = marked_replacement(cx);
    let field = work.visual.debug_bounds("find-replacement").unwrap();
    work.update(|view, window, cx| {
        let range = view.marked_text_range(window, cx).unwrap();
        let bounds = view.input.line_bounds.unwrap();
        let candidate = view.bounds_for_range(range, bounds, window, cx).unwrap();
        let line = length(cx.global::<ThemeAdapter>().scales.typography.ui_md.line);
        assert_eq!(candidate.bottom(), bounds.top() + line);
        assert!(candidate.top() >= field.top() && candidate.bottom() <= field.bottom());
        assert!(candidate.left() >= field.left() && candidate.right() <= field.right());
        assert!(candidate.size.width > gpui::Pixels::ZERO);
    });
}

use crate::state::{documents::DocumentEdit, find_results::ReplaceOutcome};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use tempest_history::{HistoryStore, Retention};
use tempest_text::{Change, EditKind, Transaction};

impl Workbench {
    fn with_history(&mut self) -> HistoryStore {
        let path = self.root.path().join(".support");
        self.update(|view, _, _| view.begin_git_trust(path.clone()));
        HistoryStore::open(&path, Retention::default()).unwrap()
    }

    fn flush_history(&self) {
        self.read(|view, _| view.history_recorder().unwrap())
            .flush_for_test();
    }

    fn select_replace_row(&mut self, row: usize) {
        self.update(|view, window, cx| {
            view.focus_find_window(Focus::Tree, window, cx);
            view.select_find_row(row, cx);
        });
    }

    fn confirm_replace(&mut self) {
        assert!(
            self.visual
                .debug_bounds("find-replace-confirmation")
                .is_some()
        );
        self.click("find-confirm-replace");
    }

    fn replaced(&mut self) {
        self.until(|view| {
            view.find_window.replace.running.is_none()
                && view
                    .find_window
                    .window
                    .active()
                    .unwrap()
                    .replace_outcome
                    .is_some()
        });
    }

    fn outcome<R>(&self, read: impl FnOnce(&ReplaceOutcome) -> R) -> R {
        self.read(|view, _| {
            read(
                view.find_window
                    .window
                    .active()
                    .unwrap()
                    .replace_outcome
                    .as_ref()
                    .unwrap(),
            )
        })
    }

    fn disk(&self, path: &str) -> String {
        fs::read_to_string(self.root.path().join(path)).unwrap()
    }

    fn buffer(&self, path: &str) -> (String, bool) {
        let absolute = self.root.path().join(path).canonicalize().unwrap();
        self.read(|view, _| {
            let doc = view
                .documents
                .tabs
                .iter()
                .find(|doc| doc.matches_file_path(&absolute))
                .unwrap();
            (doc.buffer.as_ref().unwrap().serialize(), doc.dirty)
        })
    }

    fn append_unsaved(&mut self, path: &str, text: &str) {
        let absolute = self.root.path().join(path).canonicalize().unwrap();
        self.update(|view, _, cx| {
            let doc = view
                .documents
                .tabs
                .iter_mut()
                .find(|doc| doc.matches_file_path(&absolute))
                .unwrap();
            let end = doc.buffer.as_ref().unwrap().len_bytes();
            let transaction = Transaction::new(
                vec![Change::new(end..end, text)],
                doc.selections.clone(),
                doc.selections.clone(),
            );
            doc.apply(&transaction, EditKind::Isolated, Duration::ZERO)
                .unwrap();
            cx.notify();
        });
    }

    fn replay(&mut self, path: &str, edit: DocumentEdit<'_>) {
        let absolute = self.root.path().join(path).canonicalize().unwrap();
        self.update(|view, _, cx| {
            let doc = view
                .documents
                .tabs
                .iter_mut()
                .find(|doc| doc.matches_file_path(&absolute))
                .unwrap();
            doc.apply(edit, EditKind::Isolated, Duration::ZERO).unwrap();
            cx.notify();
        });
    }
}

#[gpui::test]
fn replacing_two_occurrences_of_an_open_file_one_after_the_other_applies_both(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit hit")]);
    work.open_file("a.ts");
    work.replace_search("hit", "replacement", false, "");
    work.select_replace_row(1);
    work.click("find-replace");
    work.replaced();
    assert_eq!(work.buffer("a.ts"), ("replacement hit".into(), true));
    assert_eq!(work.matches(), 1);
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        let selected = session.selected.as_ref().unwrap();
        let tree_file = session.tree.files().next().unwrap();
        assert_eq!(session.tree.index_of(selected), Some(1));
        assert_eq!(tree_file.occurrences[0].range, 12..15);
        let doc = view.documents.active().unwrap();
        assert_eq!(tree_file.overlay_version, Some((doc.id, doc.version)));
    });
    work.click("find-replace");
    work.replaced();
    assert_eq!(
        work.buffer("a.ts"),
        ("replacement replacement".into(), true)
    );
    assert_eq!(work.disk("a.ts"), "hit hit");
    work.outcome(|outcome| assert_eq!((outcome.replaced, outcome.stale), (1, 0)));
    assert_eq!(work.matches(), 0);
}

#[gpui::test]
fn replacing_two_occurrences_of_a_closed_file_one_after_the_other_applies_both(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a[1].ts", "hit hit")]);
    let history = work.with_history();
    work.replace_search("hit", "replacement", false, "");
    work.select_replace_row(1);
    for expected in ["replacement hit", "replacement replacement"] {
        work.click("find-replace");
        work.confirm_replace();
        work.replaced();
        assert_eq!(work.disk("a[1].ts"), expected);
        work.outcome(|outcome| assert_eq!((outcome.replaced, outcome.stale), (1, 0)));
    }
    let path = work.root.path().join("a[1].ts");
    work.flush_history();
    let revisions = history.revisions(&path).unwrap();
    assert_eq!(revisions.len(), 3);
    assert_eq!(
        history.content(&path, revisions[0].id).unwrap(),
        b"replacement replacement"
    );
    assert_eq!(
        history.content(&path, revisions[1].id).unwrap(),
        b"replacement hit"
    );
    assert_eq!(history.content(&path, revisions[2].id).unwrap(), b"hit hit");
}

#[gpui::test]
fn two_open_files_each_receive_one_undo_step_and_are_left_unsaved(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("dirty.ts", "hit hit\n"), ("clean.ts", "hit hit\n")]);
    work.open_file("dirty.ts");
    work.append_unsaved("dirty.ts", "earlier unsaved text\n");
    work.open_file("clean.ts");
    work.replace_search("hit", "new", false, "");
    work.click("find-replace-all");
    work.replaced();
    assert!(work.visual.debug_bounds("find-replace-save-all").is_some());
    for (path, suffix) in [("dirty.ts", "earlier unsaved text\n"), ("clean.ts", "")] {
        assert_eq!(work.buffer(path), (format!("new new\n{suffix}"), true));
        assert_eq!(work.disk(path), "hit hit\n");
        work.replay(path, DocumentEdit::Undo);
        assert_eq!(
            work.buffer(path),
            (format!("hit hit\n{suffix}"), !suffix.is_empty())
        );
        work.replay(path, DocumentEdit::Redo);
        assert_eq!(work.buffer(path), (format!("new new\n{suffix}"), true));
    }
}

#[gpui::test]
fn closed_replace_accepts_an_already_recorded_preimage(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit")]);
    let history = work.with_history();
    let path = work.root.path().join("a.ts");
    let revision = history.record(&path, b"hit").unwrap().unwrap();
    work.replace_search("hit", "new", false, "a.ts");
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("a.ts"), "new");
    work.outcome(|outcome| assert_eq!((outcome.replaced, outcome.no_history), (1, 0)));
    work.flush_history();
    let revisions = history.revisions(&path).unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[1].id, revision.id);
    assert_eq!(history.content(&path, revisions[0].id).unwrap(), b"new");
    assert_eq!(history.content(&path, revision.id).unwrap(), b"hit");
}

#[gpui::test]
fn closed_file_confirmation_precedes_one_atomic_write_and_history_revisions(
    cx: &mut TestAppContext,
) {
    use std::io::Read as _;
    let mut work = Workbench::open(cx, &[("a.ts", "hit\r\nhit\r\n"), ("b.ts", "hit")]);
    let history = work.with_history();
    work.open_file("b.ts");
    work.replace_search("hit", "new", false, "");
    let path = work.root.path().join("a.ts");
    let mut before = fs::File::open(&path).unwrap();
    let inode = before.metadata().unwrap().ino();
    work.click("find-replace-all");
    work.read(|view, _| {
        assert_eq!(
            view.find_window
                .replace
                .confirmation
                .as_ref()
                .unwrap()
                .message(),
            "Replace 3 in 2 files? 1 file is not open and cannot be undone in Tempest.",
        );
    });
    assert!(history.revisions(&path).unwrap().is_empty());
    assert_eq!(work.buffer("b.ts"), ("hit".into(), false));
    work.keys("escape");
    assert!(
        work.visual
            .debug_bounds("find-replace-confirmation")
            .is_none()
    );
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    work.click("find-replace-all");
    work.keys("enter");
    work.replaced();
    assert_eq!(work.disk("a.ts"), "new\r\nnew\r\n");
    assert_ne!(fs::metadata(&path).unwrap().ino(), inode);
    let mut before_bytes = Vec::new();
    before.read_to_end(&mut before_bytes).unwrap();
    assert_eq!(before_bytes, b"hit\r\nhit\r\n");
    work.flush_history();
    let revisions = history.revisions(&path).unwrap();
    assert_eq!(revisions.len(), 2);
    assert_eq!(
        history.content(&path, revisions[0].id).unwrap(),
        b"new\r\nnew\r\n"
    );
    assert_eq!(
        history.content(&path, revisions[1].id).unwrap(),
        before_bytes
    );
    assert_eq!(work.buffer("b.ts"), ("new".into(), true));
}

#[gpui::test]
fn replacing_a_file_row_skips_excluded_occurrences_and_other_files(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit hit hit"), ("b.ts", "hit")]);
    work.open_file("a.ts");
    work.open_file("b.ts");
    work.replace_search("hit", "replacement", false, "");
    work.select_replace_row(2);
    work.keys("backspace");
    work.select_replace_row(0);
    work.click("find-replace");
    work.replaced();
    assert_eq!(
        work.buffer("a.ts"),
        ("replacement hit replacement".into(), true)
    );
    assert_eq!(work.buffer("b.ts"), ("hit".into(), false));
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert_eq!(session.excluded.len(), 1);
        assert_eq!(session.excluded.iter().next().unwrap().range, 12..15);
    });
    work.click("find-replace-all");
    work.replaced();
    assert_eq!(
        work.buffer("a.ts"),
        ("replacement hit replacement".into(), true)
    );
    assert_eq!(work.buffer("b.ts"), ("replacement".into(), true));
}

#[gpui::test]
fn regex_groups_are_expanded_at_apply_time_and_masks_limit_closed_files(cx: &mut TestAppContext) {
    let mut work = Workbench::open(
        cx,
        &[
            ("a.ts", "item1 item2 item3"),
            ("b.spec.ts", "item4"),
            ("c.js", "item5"),
        ],
    );
    let _history = work.with_history();
    work.replace_search(r"item(\d)", "project-$1", true, "*.ts,!*.spec.ts");
    work.select_replace_row(2);
    work.keys("backspace");
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("a.ts"), "project-1 item2 project-3");
    assert_eq!(work.disk("b.spec.ts"), "item4");
    assert_eq!(work.disk("c.js"), "item5");
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert_eq!(session.excluded.len(), 1);
        assert_eq!(session.excluded.iter().next().unwrap().range, 10..15);
        assert!(!session.can_replace());
    });
}

#[gpui::test]
fn rooted_masks_intersect_the_directory_for_preview_and_replace_all(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle"), ("tests/b.ts", "needle")]);
    let _history = work.with_history();
    let mut search = |masks: &str| {
        work.update(|view, window, cx| {
            view.begin_text_find(
                TextQuery {
                    pattern: "needle".into(),
                    replace: Some("updated".into()),
                    masks: masks.into(),
                    directory: Some("src".into()),
                    ..Default::default()
                },
                window,
                cx,
            );
            view.start_text_find(cx);
        });
        work.finished();
        work.paths()
    };
    assert_eq!(search("/tests/**/*.ts"), Vec::<String>::new());
    assert_eq!(search("/src/**/*.ts,/tests/**/*.ts"), ["src/a.ts"]);
    assert_eq!(work.replacements(), ["updated"]);
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("src/a.ts"), "updated");
    assert_eq!(work.disk("tests/b.ts"), "needle");
}

#[gpui::test]
fn replace_only_reruns_keep_anchored_exclusions_after_external_edits(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit stay\nhit change\n")]);
    let _history = work.with_history();
    work.replace_search("hit", "first", false, "");
    work.select_replace_row(1);
    work.keys("backspace");
    fs::write(
        work.root.path().join("a.ts"),
        "prefix\nhit stay\nhit change\n",
    )
    .unwrap();
    work.field(Focus::Replace);
    work.keys("cmd-a");
    work.input("second");
    work.finished();
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("a.ts"), "prefix\nhit stay\nsecond change\n");
    fs::write(
        work.root.path().join("a.ts"),
        "prefix\nhit edited\nsecond change\n",
    )
    .unwrap();
    work.field(Focus::Replace);
    work.keys("cmd-a");
    work.input("third");
    work.finished();
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert!(status_text(session, false).contains("1 exclusion dropped because files changed"));
    });
    work.update(|view, window, cx| {
        view.resize_dock(
            cx.global::<ThemeAdapter>().scales.metric.dock_height_min,
            cx.global::<ThemeAdapter>(),
            window,
        );
        cx.notify();
    });
    work.visual.run_until_parked();
    let notice = work.visual.debug_bounds("find-status").unwrap();
    assert!(notice.size.width > gpui::Pixels::ZERO);
}

#[gpui::test]
fn replace_all_skips_every_candidate_for_an_ambiguous_exclusion(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit\nhit\ncomment\nhit distinct\n")]);
    let _history = work.with_history();
    work.replace_search("hit", "first", false, "");
    work.select_replace_row(1);
    work.keys("backspace");
    fs::write(
        work.root.path().join("a.ts"),
        "hit\nhit\nchanged\nhit distinct\n",
    )
    .unwrap();
    work.field(Focus::Replace);
    work.keys("cmd-a");
    work.input("second");
    work.finished();
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("a.ts"), "hit\nhit\nchanged\nsecond distinct\n");
}

#[gpui::test]
fn stale_open_and_disk_files_and_read_only_files_remain_in_the_results(cx: &mut TestAppContext) {
    let mut work = Workbench::open(
        cx,
        &[
            ("dirty.ts", "hit"),
            ("disk.ts", "hit"),
            ("locked.ts", "hit"),
            ("skip.ts", "hit"),
            ("updated.ts", "hit"),
            ("last.ts", "hit"),
        ],
    );
    let history = work.with_history();
    work.open_file("dirty.ts");
    work.open_file("locked.ts");
    work.open_file("updated.ts");
    let invalid = work.root.path().join("skip.ts");
    fs::write(&invalid, b"hit \xff").unwrap();
    let disk = work.root.path().join("disk.ts");
    work.replace_search("hit", "new", false, "");
    work.update(|view, _, _| {
        let locked = view
            .documents
            .tabs
            .iter_mut()
            .find(|doc| doc.path.ends_with("locked.ts"))
            .unwrap();
        locked.read_only_reason = Some("Read-only test tab".into());
    });
    work.append_unsaved("dirty.ts", " changed");
    fs::write(&disk, "hit changed").unwrap();
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    work.outcome(|outcome| {
        assert_eq!(
            (
                outcome.replaced,
                outcome.files,
                outcome.stale,
                outcome.read_only
            ),
            (2, 2, 2, 2)
        );
        assert!(outcome.failed.is_empty());
    });
    assert_eq!(work.matches(), 4);
    assert_eq!(work.buffer("dirty.ts"), ("hit changed".into(), true));
    assert_eq!(work.buffer("locked.ts"), ("hit".into(), false));
    assert_eq!(work.disk("disk.ts"), "hit changed");
    assert!(history.revisions(&disk).unwrap().is_empty());
    assert!(history.revisions(&invalid).unwrap().is_empty());
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert_eq!(status_text(session, false),
            "Replaced 2 in 2 files · 2 changed since the preview, rerun to include them · 2 read-only");
    });
}

#[gpui::test]
fn a_file_opened_since_the_preview_is_stale(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit")]);
    work.replace_search("hit", "new", false, "");
    work.open_file("a.ts");
    work.click("find-replace-all");
    work.replaced();
    assert!(
        work.visual
            .debug_bounds("find-replace-confirmation")
            .is_none()
    );
    work.outcome(|outcome| assert_eq!((outcome.stale, outcome.read_only), (1, 0)));
    assert_eq!(work.buffer("a.ts"), ("hit".into(), false));
    assert_eq!(work.disk("a.ts"), "hit");
}

#[gpui::test]
fn a_closed_file_without_history_is_not_written(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit")]);
    work.replace_search("hit", "new", false, "");
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.disk("a.ts"), "hit");
    work.outcome(|outcome| {
        assert_eq!(outcome.no_history, 1);
        assert!(crate::find_replace::outcome_text(outcome).contains("local history"));
    });
}

#[gpui::test]
fn a_closed_read_only_file_and_a_file_above_the_history_limit_are_not_written(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("read-only.txt", "hit"), ("large.txt", "hit")]);
    let history = work.with_history();
    let readonly = work.root.path().join("read-only.txt");
    fs::set_permissions(&readonly, fs::Permissions::from_mode(0o444)).unwrap();
    let large = work.root.path().join("large.txt");
    let mut bytes = b"hit\n".to_vec();
    bytes.extend("other\n".bytes().cycle().take(8 * 1024 * 1024));
    fs::write(&large, &bytes).unwrap();
    work.replace_search("hit", "new", false, "");
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    work.outcome(|outcome| assert_eq!((outcome.no_history, outcome.read_only), (1, 1)));
    assert_eq!(work.disk("read-only.txt"), "hit");
    assert_eq!(fs::read(&large).unwrap(), bytes);
    assert!(history.revisions(&readonly).unwrap().is_empty());
    assert!(history.revisions(&large).unwrap().is_empty());
}

#[gpui::test]
fn both_apply_actions_are_disabled_during_closed_file_writes(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit hit")]);
    let _history = work.with_history();
    work.replace_search("hit", "new", false, "");
    work.select_replace_row(1);
    work.click("find-replace-all");
    work.update(|view, window, cx| {
        view.confirm_find_replace(window, cx);
        assert!(view.find_window.replace.running.is_some());
        let context = view.action_context();
        for id in [
            ActionId::ReplaceSelectedInFiles,
            ActionId::ReplaceAllInFiles,
        ] {
            assert!(!id.spec().enabled(&context, true));
        }
    });
    work.replaced();
    assert_eq!(work.disk("a.ts"), "new new");
}

#[gpui::test]
fn capped_results_disable_bulk_replace_but_keep_occurrence_replace(cx: &mut TestAppContext) {
    let text = "hit\n".repeat(20_001);
    let mut work = Workbench::open(cx, &[("a.ts", &text)]);
    let _history = work.with_history();
    work.replace_search("hit", "new", false, "");
    work.select_replace_row(0);
    for group in [false, true] {
        work.update(|view, window, cx| {
            if group {
                use crate::state::find_results::{GroupKind, RowKey};
                view.find_window.window.active_mut().unwrap().selected =
                    Some(RowKey::Group(GroupKind::All));
            }
            let context = view.action_context();
            assert!(
                !ActionId::ReplaceSelectedInFiles
                    .spec()
                    .enabled(&context, true)
            );
            view.request_find_replace(false, window, cx);
            assert!(view.find_window.replace.confirmation.is_none());
        });
    }
    work.select_replace_row(1);
    work.read(|view, _| {
        use crate::state::actions::ActionId;
        let context = view.action_context();
        assert!(!ActionId::ReplaceAllInFiles.spec().enabled(&context, true));
        assert!(
            ActionId::ReplaceSelectedInFiles
                .spec()
                .enabled(&context, true)
        );
    });
    work.click("find-replace-all");
    assert!(
        work.visual
            .debug_bounds("find-replace-confirmation")
            .is_none()
    );
    assert_eq!(work.disk("a.ts"), text);
    work.click("find-replace");
    work.confirm_replace();
    work.replaced();
    assert_eq!(
        work.disk("a.ts"),
        format!("new\n{}", "hit\n".repeat(20_000))
    );
}

#[gpui::test]
fn an_external_save_during_closed_replace_is_skipped_as_stale(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit")]);
    let _history = work.with_history();
    work.replace_search("hit", "new", false, "");
    work.click("find-replace-all");

    let path = work.root.path().join("a.ts");
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let writer = {
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            barrier.wait();
            let result = fs::write(path, "hit and newer bytes");
            barrier.wait();
            result.unwrap();
        })
    };
    work.update(move |view, _, _| {
        view.find_window.replace.before_publish = Some(Box::new(move || {
            barrier.wait();
            barrier.wait();
        }));
    });
    work.confirm_replace();
    work.replaced();
    writer.join().unwrap();
    assert_eq!(work.disk("a.ts"), "hit and newer bytes");
    work.outcome(|outcome| assert_eq!((outcome.replaced, outcome.stale), (0, 1)));
}

#[gpui::test]
fn a_file_opened_during_closed_replace_is_skipped_as_stale(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit")]);
    let _history = work.with_history();
    let path = work.root.path().join("a.ts");
    let opened = crate::document_view::read_document(path, Some(work.root.path().into())).unwrap();
    let key = opened.0.disk.key().clone();
    work.replace_search("hit", "new", false, "");
    work.click("find-replace-all");
    work.update(|view, window, cx| {
        view.confirm_find_replace(window, cx);
        assert!(view.find_window.replace.running.is_some());
        let id = view
            .activate_configured_navigation(&key, Some(opened))
            .unwrap();
        let doc = view.documents.get_mut(id).unwrap();
        let transaction = Transaction::new(
            vec![Change::new(3..3, " unsaved")],
            doc.selections.clone(),
            doc.selections.clone(),
        );
        doc.apply(&transaction, EditKind::Isolated, Duration::ZERO)
            .unwrap();
        cx.notify();
    });
    work.replaced();
    assert_eq!(work.disk("a.ts"), "hit");
    assert_eq!(work.buffer("a.ts"), ("hit unsaved".into(), true));
    work.outcome(|outcome| assert_eq!((outcome.replaced, outcome.stale), (0, 1)));
}

#[gpui::test]
fn replace_all_skips_excluded_files_whether_open_or_closed(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit hit"), ("b.ts", "hit"), ("c.ts", "hit")]);
    let history = work.with_history();
    work.open_file("a.ts");
    work.replace_search("hit", "new", false, "");
    // Rows: 0 a.ts, 1-2 its hits, 3 b.ts, 4 its hit, 5 c.ts, 6 its hit.
    work.select_replace_row(0);
    work.keys("backspace");
    work.select_replace_row(3);
    work.keys("backspace");
    work.read(|view, _| assert_eq!(view.find_window.window.active().unwrap().excluded.len(), 3));
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.buffer("a.ts"), ("hit hit".into(), false));
    assert_eq!(work.disk("a.ts"), "hit hit");
    assert_eq!(work.disk("b.ts"), "hit");
    assert_eq!(work.disk("c.ts"), "new");
    assert!(
        history
            .revisions(&work.root.path().join("b.ts"))
            .unwrap()
            .is_empty()
    );
    work.outcome(|outcome| assert_eq!((outcome.replaced, outcome.files, outcome.stale), (1, 1, 0)));
}

#[gpui::test]
fn single_replacements_then_replace_all_leave_nothing_stale(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "hit hit"), ("b.ts", "hit hit")]);
    let _history = work.with_history();
    work.open_file("a.ts");
    work.replace_search("hit", "new", false, "");
    // Rows: 0 a.ts, 1-2 its hits, 3 b.ts, 4-5 its hits.
    work.select_replace_row(1);
    work.click("find-replace");
    work.replaced();
    // Rows now: 0 a.ts, 1 its remaining hit, 2 b.ts, 3-4 its hits.
    work.select_replace_row(3);
    work.click("find-replace");
    work.confirm_replace();
    work.replaced();
    assert_eq!(work.buffer("a.ts"), ("new hit".into(), true));
    assert_eq!(work.disk("b.ts"), "new hit");
    assert_eq!(work.matches(), 2);
    work.click("find-replace-all");
    work.confirm_replace();
    work.replaced();
    work.outcome(|outcome| {
        assert_eq!(
            (
                outcome.replaced,
                outcome.files,
                outcome.stale,
                outcome.read_only
            ),
            (2, 2, 0, 0)
        )
    });
    assert_eq!(work.buffer("a.ts"), ("new new".into(), true));
    assert_eq!(work.disk("a.ts"), "hit hit");
    assert_eq!(work.disk("b.ts"), "new new");
    assert_eq!(work.matches(), 0);
}

#[gpui::test]
fn a_hit_only_in_unsaved_text_is_replaced_in_the_buffer_and_not_on_disk(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "saved\n")]);
    work.open_file("a.ts");
    work.append_unsaved("a.ts", "hit\n");
    work.replace_search("hit", "new", false, "");
    assert_eq!(work.matches(), 1);
    work.click("find-replace-all");
    work.replaced();
    assert!(
        work.visual
            .debug_bounds("find-replace-confirmation")
            .is_none()
    );
    assert_eq!(work.buffer("a.ts"), ("saved\nnew\n".into(), true));
    assert_eq!(work.disk("a.ts"), "saved\n");
    work.replay("a.ts", DocumentEdit::Undo);
    assert_eq!(work.buffer("a.ts"), ("saved\nhit\n".into(), true));
}
