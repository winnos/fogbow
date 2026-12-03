//! The Bookmarks dock panel and its description editor.
use std::{
    collections::BTreeMap,
    io::ErrorKind,
    ops::Range,
    path::{Path, PathBuf},
};

use gpui::{prelude::*, *};
use tempest_bookmarks::{Bookmark, BookmarkId, Target};

use crate::{
    foundation::Foundation,
    owned_popup::Owned,
    state::{
        bookmarks,
        bookmarks_window::{Model, Row, detail, target_label},
        dialog::Dialog,
        dock::ToolWindowId,
        file_policy::FILE_THRESHOLDS,
        popup::Popup,
        virtual_tree::Key,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

const PREVIEW_CHARS: usize = 256;

#[derive(Default)]
pub(crate) struct Panel {
    pub(crate) model: Model,
    scroll: UniformListScrollHandle,
    files: BTreeMap<PathBuf, FileDetails>,
    pub(crate) files_current: bool,
    read: Option<Task<()>>,
}

#[derive(Default)]
struct FileDetails {
    missing: bool,
    lines: BTreeMap<usize, String>,
}

fn read_details(root: &Path, path: &Path, mut rows: Vec<usize>) -> FileDetails {
    let path = match root.join(path).canonicalize() {
        Ok(path) if path.starts_with(root) => path,
        Ok(_) => return FileDetails::default(),
        Err(error) => {
            return FileDetails {
                missing: error.kind() == ErrorKind::NotFound,
                ..FileDetails::default()
            };
        }
    };
    let mut file = FileDetails::default();
    if rows.is_empty() {
        return file;
    }
    let bytes = match tempest_project::read_bounded(&path, FILE_THRESHOLDS.max_file_bytes) {
        Ok(bytes) => bytes,
        Err(error) => {
            file.missing = error.kind() == ErrorKind::NotFound;
            return file;
        }
    };
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return file;
    };
    rows.sort_unstable();
    rows.dedup();
    let mut lines = text.split('\n');
    let mut previous = 0;
    for row in rows {
        let Some(line) = lines.nth(row - previous) else {
            break;
        };
        file.lines
            .insert(row, line.trim().chars().take(PREVIEW_CHARS).collect());
        previous = row + 1;
    }
    file
}

impl Foundation {
    pub(crate) fn invalidate_bookmarks_window_files(&mut self) {
        self.bookmarks_window.read = None;
        self.bookmarks_window.files_current = false;
    }

    pub(crate) fn sync_bookmarks_window(&mut self, cx: &mut Context<Self>) {
        if !self.dock.showing(ToolWindowId::Bookmarks) {
            self.invalidate_bookmarks_window_files();
            return;
        }
        let Some(store) = self.bookmarks.as_ref() else {
            return;
        };
        if self.bookmarks_window.model.update(store) {
            self.invalidate_bookmarks_window_files();
        }
        let panel = &mut self.bookmarks_window;
        if panel.files_current || panel.read.is_some() {
            return;
        }
        let files = panel.model.file_lines();
        if files.is_empty() {
            panel.files.clear();
            panel.files_current = true;
            return;
        }
        let Some(root) = self.canonical_file_operation_root.clone() else {
            return;
        };
        let read = cx.background_executor().spawn(async move {
            files
                .into_iter()
                .map(|(path, rows)| {
                    let details = read_details(&root, &path, rows);
                    (path, details)
                })
                .collect()
        });
        panel.read = Some(cx.spawn(async move |owner, cx| {
            let files = read.await;
            let _ = owner.update(cx, |view, cx| {
                let panel = &mut view.bookmarks_window;
                panel.files = files;
                panel.files_current = true;
                panel.read = None;
                cx.notify();
            });
        }));
    }

    pub(crate) fn bookmarks_window_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.tool_window_focused(ToolWindowId::Bookmarks) {
            return false;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let edit = (key == "f2" && modifiers == Modifiers::default())
            || (key == "f6"
                && modifiers
                    == (Modifiers {
                        shift: true,
                        ..Modifiers::default()
                    }));
        if !edit
            && (modifiers != Modifiers::default()
                || !matches!(
                    key,
                    "up" | "down" | "left" | "right" | "enter" | "backspace" | "delete"
                ))
        {
            return false;
        }
        let tree = &mut self.bookmarks_window.model.tree;
        let selected = tree.selected().cloned();
        let mark = selected.as_ref().and_then(|key| match tree.get(key) {
            Some(Row::Bookmark(mark)) => Some(mark.id),
            _ => None,
        });
        match key {
            "up" => tree.move_selection(-1),
            "down" => tree.move_selection(1),
            "left" | "right" if mark.is_none() => {
                if let Some(selected) = selected
                    && tree.expanded().contains(&selected) == (key == "left")
                {
                    tree.toggle(&selected);
                }
            }
            "left" => {
                if let Some(mut selected) = selected {
                    selected.pop();
                    tree.select(Some(selected));
                }
            }
            "enter" => {
                if let Some(selected) = selected {
                    self.activate_bookmarks_window_row(&selected, window, cx);
                }
            }
            "delete" | "backspace" => {
                if let Some(mark) = mark {
                    self.remove_window_bookmark(mark, cx);
                    self.sync_bookmarks_window(cx);
                }
            }
            _ if edit => {
                if let Some(mark) = mark {
                    self.open_bookmark_description(mark, window, cx);
                }
            }
            _ => {}
        }
        if let Some(index) = self.bookmarks_window.model.selected_index() {
            self.bookmarks_window
                .scroll
                .scroll_to_item(index, ScrollStrategy::Nearest);
        }
        cx.notify();
        true
    }

    fn remove_window_bookmark(&mut self, id: BookmarkId, cx: &mut Context<Self>) {
        let removed_line_path = self
            .bookmark_by_id(id)
            .filter(|mark| matches!(mark.target, Target::Line(_)))
            .map(|mark| mark.path.clone());
        let Some(store) = self.bookmarks.as_mut() else {
            return;
        };
        let result = store.remove(id);
        if result.is_ok()
            && let Some(relative) = removed_line_path
            && bookmarks::lines(store, &relative).next().is_none()
            && let Some(root) = &self.canonical_file_operation_root
        {
            let path = root.join(relative);
            for doc in &mut self.documents.tabs {
                if doc.matches_file_path(&path) {
                    doc.bookmark_edits = None;
                }
            }
        }
        self.finish_bookmarks_window_edit(result, cx);
    }

    fn finish_bookmarks_window_edit(
        &mut self,
        result: Result<(), tempest_bookmarks::BookmarkError>,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = &result {
            self.replace_dialog(Some(Dialog::notice(
                "Could not update bookmark".into(),
                error.to_string(),
            )));
        }
        self.handle_bookmark_result(result);
        cx.notify();
    }

    pub(crate) fn open_bookmark_description(
        &mut self,
        id: BookmarkId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mark) = self.bookmark_by_id(id) else {
            return;
        };
        let description = mark.description.clone();
        self.open_owned_popup(
            Owned::BookmarkDescription(id),
            Popup::input_only(),
            window,
            cx,
        );
        let input = self.line_input.as_mut().unwrap();
        input.buffer = tempest_text::Buffer::new(&description);
        input.selections = tempest_text::SelectionSet::caret(input.buffer.len_bytes());
    }

    pub(crate) fn bookmark_description_key(
        &mut self,
        id: BookmarkId,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "enter" => {
                let Some((store, input)) = self.bookmarks.as_mut().zip(self.line_input.as_ref())
                else {
                    return true;
                };
                let result = store.set_description(id, &input.text());
                self.close_popup(window, cx);
                if self.dock.showing(ToolWindowId::Bookmarks) {
                    self.focus_tool_window(ToolWindowId::Bookmarks, window, cx);
                }
                self.finish_bookmarks_window_edit(result, cx);
            }
            "escape" => self.close_popup(window, cx),
            _ => return false,
        }
        true
    }

    pub(crate) fn bookmarks_window_view(&self, a: &ThemeAdapter, cx: &Context<Self>) -> AnyElement {
        let tree = &self.bookmarks_window.model.tree;
        if tree.is_empty() {
            return crate::dock_panels::empty_panel(ToolWindowId::Bookmarks, a);
        }
        uniform_list(
            "bookmarks-list",
            tree.len(),
            cx.processor(|view, range: Range<usize>, _, cx| {
                range
                    .map(|index| view.bookmarks_window_row(index, cx))
                    .collect()
            }),
        )
        .debug_selector(|| "bookmarks-window".into())
        .flex_1()
        .min_h(length(a.scales.space.step_0))
        .w_full()
        .track_scroll(&self.bookmarks_window.scroll)
        .into_any_element()
    }

    fn activate_bookmarks_window_row(
        &mut self,
        key: &Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tree = &mut self.bookmarks_window.model.tree;
        match tree.get(key) {
            Some(Row::File { .. }) => {
                tree.toggle(key);
            }
            Some(Row::Bookmark(mark)) => {
                let id = mark.id;
                self.jump_to_bookmark(id, window, cx);
            }
            None => {}
        }
    }

    fn bookmarks_window_row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let a = cx.global::<ThemeAdapter>();
        let c = &a.theme.color;
        let s = &a.scales;
        let tree = &self.bookmarks_window.model.tree;
        let row = &tree.rows()[index];
        let node = tree.get(&row.key).unwrap();
        let details = self.bookmarks_window.files.get(node.path());
        let missing = details.is_some_and(|file| file.missing);
        let tint = color(if missing {
            c.text_muted
        } else {
            c.text_primary
        });
        let selected = tree.selected() == Some(&row.key);
        let select = row.key.clone();
        let el = div()
            .id(("bookmarks-row", index))
            .debug_selector(move || {
                if missing {
                    format!("bookmarks-missing-row-{index}")
                } else {
                    format!("bookmarks-row-{index}")
                }
            })
            .flex()
            .items_center()
            .w_full()
            .h(length(s.metric.tree_row_height))
            .pl(length(
                s.metric.dock_tab_padding_x + row.depth as f32 * s.metric.tree_indent,
            ))
            .pr(length(s.metric.dock_tab_padding_x))
            .gap(length(s.space.step_2))
            .text_color(tint)
            .when(selected, |el| el.bg(color(c.fill_selected)))
            .when(!selected, |el| el.hover(|el| el.bg(color(c.fill_hover))))
            .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
                view.focus_tool_window(ToolWindowId::Bookmarks, window, cx);
                view.bookmarks_window
                    .model
                    .tree
                    .select(Some(select.clone()));
                if event.click_count() >= 2 {
                    view.activate_bookmarks_window_row(&select, window, cx);
                }
                cx.notify();
            }));
        let label = |text: String| {
            div()
                .min_w(length(s.space.step_0))
                .flex_1()
                .truncate()
                .child(text)
        };
        match node {
            Row::File { path, count } => {
                let toggle = row.key.clone();
                el.child(
                    div()
                        .id(("bookmarks-chevron", index))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .w(length(s.metric.tree_chevron_box))
                        .h_full()
                        .cursor_pointer()
                        .child(
                            svg()
                                .path(if row.expanded {
                                    "icons/chevron-down.svg"
                                } else {
                                    "icons/chevron-right.svg"
                                })
                                .size(length(s.metric.icon_sm))
                                .text_color(tint),
                        )
                        .on_click(cx.listener(move |view, _, window, cx| {
                            cx.stop_propagation();
                            view.focus_tool_window(ToolWindowId::Bookmarks, window, cx);
                            let tree = &mut view.bookmarks_window.model.tree;
                            tree.select(Some(toggle.clone()));
                            tree.toggle(&toggle);
                            cx.notify();
                        })),
                )
                .child(label(crate::state::label::single_line(
                    &path.to_string_lossy(),
                )))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_color(color(c.text_muted))
                        .child(count.to_string()),
                )
            }
            Row::Bookmark(mark) => {
                let live_line = self.bookmarked_line(mark);
                let stored_line = match mark.target {
                    Target::Line(row) => details.and_then(|file| file.lines.get(&row)),
                    Target::File => None,
                };
                let description = detail(
                    mark,
                    missing,
                    live_line.as_deref().or(stored_line.map(String::as_str)),
                );
                el.child(
                    div()
                        .flex_shrink_0()
                        .child(if let Some(mnemonic) = mark.mnemonic {
                            div()
                                .text_color(if missing { tint } else { color(c.accent_fg) })
                                .child(mnemonic.get().to_string())
                                .into_any_element()
                        } else {
                            svg()
                                .path("icons/bookmark.svg")
                                .size(length(s.metric.icon_sm))
                                .text_color(tint)
                                .into_any_element()
                        }),
                )
                .child(div().flex_shrink_0().child(target_label(mark.target)))
                .child(
                    label(description.clone())
                        .debug_selector(move || format!("bookmarks-detail-{description}"))
                        .text_color(color(c.text_muted)),
                )
            }
        }
    }

    fn bookmarked_line(&self, mark: &Bookmark) -> Option<String> {
        let Target::Line(row) = mark.target else {
            return None;
        };
        if !mark.description.trim().is_empty() {
            return None;
        }
        let path = self
            .canonical_file_operation_root
            .as_ref()?
            .join(&mark.path);
        let doc = self
            .documents
            .tabs
            .iter()
            .find(|doc| !doc.is_diff() && doc.key().is_some_and(|key| key.path() == path))?;
        doc.buffer.as_ref()?.line(row).map(|line| {
            line.to_string()
                .trim()
                .chars()
                .take(PREVIEW_CHARS)
                .collect()
        })
    }
}
