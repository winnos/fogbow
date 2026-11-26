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
