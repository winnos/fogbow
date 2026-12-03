use std::fs;

use gpui::{EntityInputHandler, TestAppContext};
use tempest_bookmarks::Target;

use crate::{
    bookmarks_tests::Workbench,
    owned_popup::Owned,
    state::{
        dock::{Side, ToolWindowId},
        focus::FocusRegion,
    },
};

const MARK: &str = "tiếng";
const DESCRIPTION_CARD: &str = "bookmark-description-card";

#[gpui::test]
fn bookmarks_window_opens_a_line_and_deletes_the_selected_bookmark(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.caret(1);
    work.keys("f3");
    let id = work.id();
    work.update(|view, _, cx| view.close_document(id, cx));
    work.keys("cmd-2");
    assert!(work.visual.debug_bounds("dock-tab-bookmarks").is_some());
    assert!(work.visual.debug_bounds("stripe-bookmarks").is_some());
    work.read(|view, _| {
        assert_eq!(view.dock.side_of(ToolWindowId::Bookmarks), Side::Bottom);
        assert!(view.tool_window_focused(ToolWindowId::Bookmarks));
    });
    work.keys("left");
    assert!(work.visual.debug_bounds("bookmarks-row-1").is_none());
    work.keys("right down enter");
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.path, work.path.canonicalize().unwrap());
        assert_eq!(
            doc.selections.selections[0].head,
            doc.buffer.as_ref().unwrap().line_to_byte(1)
        );
        assert!(view.editor_focused());
        assert!(view.dock.showing(ToolWindowId::Bookmarks));
    });
    work.keys("cmd-2 backspace");
    assert!(work.disk_store().bookmarks().is_empty());
    assert!(work.visual.debug_bounds("bookmarks-window-empty").is_some());
}

#[gpui::test]
fn bookmarks_window_escape_focuses_the_editor_and_leaves_the_dock_visible(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    work.keys("cmd-2");
    assert!(work.visual.debug_bounds("bookmarks-window-empty").is_some());
    work.keys("escape");
    work.read(|view, _| {
        assert!(view.editor_focused());
        assert!(view.dock.showing(ToolWindowId::Bookmarks));
    });
}

#[gpui::test]
fn bookmarks_window_file_action_uses_the_project_tree_target(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.path.clone();
    work.update(|view, window, cx| {
        view.show_tool_window(ToolWindowId::Project, window, cx);
        view.project.as_ref().unwrap().update(cx, |tree, cx| {
            let key = tree.state.key_for_path(&path).unwrap();
            tree.state.select(key);
            cx.notify();
        });
    });
    work.read(|view, _| assert!(view.focus.owns(FocusRegion::Tree)));
    work.keys("f3");
    assert_eq!(work.disk_store().bookmarks()[0].target, Target::File);
    work.update(|view, _, cx| {
        assert!(
            view.project
                .as_ref()
                .unwrap()
                .update(cx, |tree, cx| { tree.request_context_path(&path, cx) })
        );
    });
    work.read(|view, _| {
        assert!(
            view.menu.as_ref().unwrap().state.levels[0]
                .rows
                .iter()
                .any(|row| {
                    row.action == Some(crate::state::actions::ActionId::ToggleBookmark)
                        && row.enabled
                })
        );
    });
    work.update(|view, window, cx| {
        view.menu_effect(
            crate::state::menu::Effect::Run(crate::state::actions::ActionId::ToggleBookmark),
            window,
            cx,
        );
    });
    assert!(work.disk_store().bookmarks().is_empty());
    work.keys("f3 cmd-2 down enter");
    work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections[0].head,
            0
        );
        assert!(view.editor_focused());
    });
}

#[gpui::test]
fn bookmarks_window_keeps_trashed_lines_and_guards_each_jump(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let trash = tempfile::tempdir().unwrap();
    let path = work.path.clone();
    let canonical = path.canonicalize().unwrap();
    work.keys("alt-f3 3 cmd-2");
    work.update(|view, _, cx| {
        view.test_trash_directory = Some(trash.path().to_owned());
        view.request_trash(path.clone(), cx);
    });
    assert!(!path.exists());
    assert!(trash.path().join("notes.txt").exists());
    work.keys("down");
    assert!(
        work.visual
            .debug_bounds("bookmarks-missing-row-1")
            .is_some()
    );
    assert!(
        work.visual
            .debug_bounds("bookmarks-detail-file not found")
            .is_some()
    );
    for keys in ["enter", "ctrl-3", "cmd-f3 3"] {
        work.update(|view, _, _| view.bookmark_notice = None);
        work.keys(keys);
        work.read(|view, _| {
            assert_eq!(
                view.bookmark_status(),
                Some("Bookmark file not found: notes.txt")
            );
            assert!(view.documents.tabs.iter().all(|doc| doc.path != canonical));
        });
        assert_eq!(work.disk_store().bookmarks().len(), 1);
    }
    work.keys("cmd-2 delete");
    assert!(work.disk_store().bookmarks().is_empty());
    assert!(work.visual.debug_bounds("bookmarks-window-empty").is_some());
}

#[gpui::test]
fn bookmarks_window_closed_file_preview_uses_the_trimmed_line(cx: &mut TestAppContext) {
    let mut work = Workbench::new(cx);
    let path = work.root.join("closed.txt");
    fs::write(&path, "first\n    trim me   \n").unwrap();
    work.open(&path);
    work.caret(1);
    work.keys("f3");
    let id = work.id();
    work.update(|view, _, cx| view.close_document(id, cx));
    work.keys("cmd-2");
    work.update(|_, _, _| {});
    assert!(
        work.visual
            .debug_bounds("bookmarks-detail-trim me")
            .is_some()
    );
}

fn description(cx: &mut TestAppContext, key: &str) -> Workbench {
    let mut work = Workbench::new(cx);
    work.keys(&format!("f3 cmd-2 down {key}"));
    assert!(work.visual.debug_bounds(DESCRIPTION_CARD).is_some());
    work.update(|view, window, cx| {
        view.replace_and_mark_text_in_range(None, MARK, None, window, cx);
    });
    work
}

#[gpui::test]
fn bookmarks_window_description_paints_marked_text(cx: &mut TestAppContext) {
    let mut work = description(cx, "f2");
    assert!(
        work.visual
            .debug_bounds("bookmark-description-input")
            .is_some()
    );
    assert_eq!(
        crate::popup::QUERY_PAINT.with(|paint| paint.borrow().clone()),
        (MARK.into(), false, false)
    );
    work.update(|view, window, cx| {
        assert_eq!(view.marked_text_range(window, cx), Some(0..5));
    });
}

#[gpui::test]
fn bookmarks_window_description_enter_commits_the_mark_before_saving(cx: &mut TestAppContext) {
    let mut work = description(cx, "f2");
    work.keys("enter");
    work.read(|view, _| {
        assert!(matches!(
            view.owned_popup(),
            Some(Owned::BookmarkDescription(_))
        ));
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), MARK);
    });
    assert!(work.disk_store().bookmarks()[0].description.is_empty());
    work.keys("enter");
    assert_eq!(work.disk_store().bookmarks()[0].description, MARK);
    assert!(work.visual.debug_bounds("bookmarks-detail-tiếng").is_some());
    work.read(|view, _| assert!(view.tool_window_focused(ToolWindowId::Bookmarks)));
    work.keys("shift-f6");
    work.read(|view, _| assert_eq!(view.line_input.as_ref().unwrap().text(), MARK));
}

#[gpui::test]
fn bookmarks_window_description_escape_clears_the_mark_before_closing(cx: &mut TestAppContext) {
    let mut work = description(cx, "shift-f6");
    work.keys("escape");
    assert!(work.visual.debug_bounds(DESCRIPTION_CARD).is_some());
    work.read(|view, _| assert!(view.input_composition().is_none()));
    work.keys("escape");
    assert!(work.visual.debug_bounds(DESCRIPTION_CARD).is_none());
    assert!(work.disk_store().bookmarks()[0].description.is_empty());
    work.read(|view, _| assert!(view.editor_focused()));
}

#[gpui::test]
fn bookmarks_window_description_tab_is_consumed_during_the_mark(cx: &mut TestAppContext) {
    let mut work = description(cx, "f2");
    work.keys("tab");
    assert!(work.visual.debug_bounds(DESCRIPTION_CARD).is_some());
    work.read(|view, _| assert_eq!(view.input_composition().unwrap().text, MARK));
    assert!(work.disk_store().bookmarks()[0].description.is_empty());
}

#[gpui::test]
fn bookmark_review_deleting_last_line_mark_restores_wrapped_editor_geometry(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::new(cx);
    let path = work.root.join("wrapped.txt");
    fs::write(&path, format!("{}\nmarked\n", "wrap me ".repeat(100))).unwrap();
    work.open(&path);
    work.update(|view, _, cx| {
        view.settings.soft_wrap = true;
        cx.notify();
    });
    work.keys("cmd-2 escape");
    let geometry = |work: &mut Workbench| {
        let mut geometry = None;
        work.update(|view, window, cx| {
            let editor = view.input.bounds.unwrap().1;
            let left = view
                .bounds_for_range(0..0, editor, window, cx)
                .unwrap()
                .left();
            let doc = view.documents.active().unwrap();
            let viewport = doc.viewport.borrow();
            let width = viewport.wrap.as_ref().unwrap().key().width;
            geometry = Some((left, width));
        });
        geometry.unwrap()
    };
    let original = geometry(&mut work);
    work.caret(1);
    work.keys("f3");
    let marked = geometry(&mut work);
    assert!(marked.0 > original.0);
    assert!(marked.1 < original.1);

    work.keys("cmd-2 down delete escape");
    assert!(work.disk_store().bookmarks().is_empty());
    assert_eq!(geometry(&mut work), original);
}
